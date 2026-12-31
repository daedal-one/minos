# MinOS System, Storage, Boot & Security Architecture

This document specifies the low-level OS architecture for **MinOS** — a NixOS-based, COSMIC-based, UXP-native, AI-native Linux desktop distribution. For desktop UX, launcher, voice, and MCP agent architecture, see [ux-architecture.md](./ux-architecture.md).

---

## 1. Core Architectural Principles

0. **TPM 2.0 and Secure Boot, always:** Without them nothing vouches for the system that starts, so MinOS does not install or start on such a computer, and no option changes that (6.1).
1. **Impermanent, Stateless Root:** `/` is an ephemeral `tmpfs` rebuilt on every boot from `/nix/store` and a minimal persistent state directory (`/persist`).
2. **Lazy, Verified `/nix/store`:** Store closures are transported over authenticated QUIC (`distd` / UXP-STORE) into a shared persistent CAS (`distd_store`, ADR-0009 CDC chunk trees) and mounted read-only via `OverlayFS` over an `EROFS` metadata image and a passthrough-capable FUSE CAS daemon (`@uxp-casd`).
3. **Minimal Two-Partition Layout:** One `FAT32` EFI System Partition (ESP) for signed boot artifacts and one big `LUKS2`-encrypted `XFS` partition for all persistent machine state, CAS blobs, and user profiles.
4. **Two-Tier Encryption:** Machine state and OS cache auto-unlock unattended at boot via **TPM2** (bound to PCR 7, the Secure Boot policy) so the system boots cleanly into `cosmic-greeter`, while user data and personal UXP keys remain sealed inside per-user **`systemd-homed` LUKS2** volumes until login (and lock on suspend).
5. **Full Boot Redundancy:** Every OS and kernel update is atomic and reboot-only, pairing **`systemd-boot` boot counting** with **pinned `distd_store` generations** and **XFS reflink `/persist` checkpoints** so a failed update, bad kernel, offline reboot, or power loss always falls back to the last blessed generation.
6. **Zero-Patch Upstream Policy:** Upstream COSMIC, ArtCraft apps, and the Linux kernel remain unpatched; integration lives in NixOS modules, `systemd-initrd`, `distd_store`, and out-of-tree Rust daemons.

---

## 2. Disk & Partition Layout

MinOS uses a minimal GPT partition table (provisionable via `systemd-repart` or `disko`) with no separate `/nix/store`, `/var`, or swap partitions (`zram` provides swap):

```text
GPT Disk
├── p1: ESP (FAT32, 1 GiB) ──────────────────────────► /boot
│       ├── EFI/systemd/systemd-boot{aa64,x64}.efi     (signed)
│       ├── EFI/Linux/minos-gen42.efi                  (blessed UKI, N-1)
│       ├── EFI/Linux/minos-gen43+3.efi                (candidate UKI, N)
│       ├── EFI/Linux/minos-rescue.efi                 (rescue UKI, excluded from TPM2 auto-unlock)
│       ├── loader/loader.conf                         (editor no)
│       └── .staging/                                  (atomic write-temp + fsync staging area)
│
└── p2: Main State (LUKS2 [TPM2 + Recovery Passphrase] → XFS) ──► /mnt/state
        ├── persist/                                   (tiny mutable machine state)
        │   ├── current/                               (bind-mounted to /etc/machine-id, /var/lib/uxp, NetworkManager, etc.)
        │   ├── gen-42/                                (XFS reflink checkpoint taken before switching to gen 43)
        │   └── failed-43/                             (state displaced by a rollback, kept for recovery)
        ├── cache/uxp/                                 (distd_store single-owner root)
        │   ├── db/                                    (redb metadata, PathInfo, generation pins, rollback watermarks)
        │   └── blobs/00..ff/<cid>                     (content-addressed verified chunk/file blobs)
        └── home/
            └── <user>.home                            (systemd-homed LUKS2 sparse image → ext4 or btrfs → /home/<user>)
```

### Why XFS for the Main Partition?

| Requirement | Why XFS Wins |
| :--- | :--- |
| **Linux VFS stack depth limit (`max_stack_depth = 2`)** | `dm-crypt` / LUKS2 operates at the block layer (depth 0). `OverlayFS` (depth 2) → `FUSE_PASSTHROUGH` (depth 1) → `XFS` (depth 0) stays strictly within the kernel limit. |
| **Hundreds of thousands of small CAS blobs** | XFS allocates **inodes dynamically** — unlike `ext4` (fixed inode table at `mkfs` time), it cannot hit `ENOSPC` from inode exhaustion on a Nix/UXP CAS. |
| **`distd_store` (`redb`) & `systemd-homed` `.home` files** | Both `redb` (CoW B-tree) and LUKS2 loopback `.home` images suffer CoW-on-CoW fragmentation on Btrfs unless `chattr +C` (`nodatacow`) is carefully applied. On XFS, both run at native speed with zero tuning. |
| **Power-fail crash recovery** | XFS's metadata journal replays cleanly in milliseconds after sudden power loss. `redb` uses explicit `fsync` + dual commit slots, eliminating XFS's un-fsynced zero-length file hazard. |
| **Mutable `/persist` rollback** | Modern XFS enables **`reflink=1`** by default, enabling instant, zero-extra-space per-generation checkpoints (`cp -a --reflink=always /mnt/state/persist/current /mnt/state/persist/gen-42`) without needing Btrfs subvolumes. |
| **Space management with `systemd-homed`** | XFS supports sparse files and `FALLOC_FL_PUNCH_HOLE` for `.home` loopback rebalancing. Its single limitation (cannot shrink the outer partition) does not matter for a single whole-disk main partition. |

### Why `systemd-homed` (`luks`) for User Profiles?

- **Two-tier security boundary:** The outer XFS partition unlocks unattended via TPM2 so the system can boot to `cosmic-greeter` without a pre-boot passphrase, while `/home/<user>.home` stays cryptographically sealed under the user's password/FIDO2 key.
- **True lock-on-suspend:** Unlike `fscrypt` (which is `ext4`-only and cannot reliably evict keys for open FDs/page cache on sleep), `systemd-homed` with `luks` executes `dm-crypt` `luksSuspend` on suspend — wiping the user's home encryption key from RAM until wake authentication.
- **Metadata privacy:** Before user login, the user's entire home directory and personal UXP keys are opaque to the live booted OS.
- **Inner filesystem inside `.home`:** Formatted as **`ext4`** or **`btrfs`** (not XFS), because `systemd-homed` automatically grows and shrinks `.home` images on login/logout.

---

## 3. Filesystem Stack & Kernel Constraints

```text
User / App Process
  ├── /               ──► tmpfs (ephemeral, recreated each boot)
  ├── /uxp            ──► FUSE (uxp-fs, per-user mount namespace, synthetic cross-device fabric)
  ├── /home/<user>    ──► ext4/btrfs inside systemd-homed LUKS2 (.home on XFS)
  └── /nix/store      ──► OverlayFS (ro, metacopy=on, redirect_dir=on, lowerdir=/run/uxp/os.erofs::/run/uxp/cas)
                            ├── Lower 0 (metadata): EROFS (/run/uxp/os.erofs — inodes, modes, symlinks, redirect xattrs)
                            └── Lower 1 (data-only `::`): FUSE (@uxp-casd, max_stack_depth=1, FUSE_PASSTHROUGH)
                                  ├── Cold reads: authenticated UXP-STORE / distd QUIC GET → BLAKE3 verify → promote to CAS
                                  └── Warm reads: zero-copy on-disk FUSE_PASSTHROUGH backing FD → XFS (depth 0; sealed memfd fallback only on stacked FS)
```

### Critical Kernel Invariants

1. **Data-Only Lower Layer (`::`):** OverlayFS must mount with `lowerdir=<erofs>::<cas>` (Linux 6.5+). Using a single `:` exposes the `00/`..`ff/` CAS shard directories in `/nix/store`.
2. **Maximum Stack Depth = 2:** `OverlayFS` (2) over `FUSE_PASSTHROUGH` (1) requires a depth-0 backing filesystem (`XFS`/`ext4`). Never place `/mnt/state/cache/uxp` on another stacked filesystem.
3. **No `fs-verity` on FUSE:** OverlayFS `verity=require` cannot be used over FUSE-backed data files. Integrity is enforced by `@uxp-casd` verifying every blob's BLAKE3 digest against its authenticated Merkle tree CID before serving bytes (`EIO` on mismatch).
4. **Zero-Copy On-Disk Passthrough (Sealed `memfd` Fallback Only):** `@uxp-casd` and `distd_store::mount` register verified read-only (`0444`) on-disk CAS blob FDs directly via `FUSE_DEV_IOC_BACKING_OPEN` (retaining up to 32,768 kernel `BackingId`s in `@uxp-casd` with zero anonymous RAM duplication and zero open userspace FDs per cached blob, sharing XFS's page cache for lazy `mmap` demand paging). Sealed `memfd`s (`F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL`, up to 16 MiB / 256 MiB total budget) are used strictly as an automatic fallback when the CAS root sits on a stacked container `OverlayFS` (`s_stack_depth >= 1`).
5. **Root-Storage Daemon Survival (`@argv[0]`):** `systemd` terminates initrd processes at `switch-root` unless their `argv[0]` begins with `@`. `@uxp-casd` uses this convention so it remains alive for the lifetime of the booted OS.
6. **Required Kernel Configs:** Linux ≥ 6.9 with `CONFIG_EROFS_FS`, `CONFIG_OVERLAY_FS`, `CONFIG_FUSE_FS`, `CONFIG_FUSE_PASSTHROUGH`, `CONFIG_DM_CRYPT`, `CONFIG_XFS_FS`, and `CONFIG_ZRAM`.

---

## 4. Boot Sequence & End-to-End Chain of Trust

```text
[1] UEFI Firmware (Secure Boot ON, Custom PK/KEK/db, UEFI setup password)
      │ verifies PE signature
      ▼
[2] systemd-boot (signed, `editor no`, automatic boot counting)
      │ selects highest-priority UKI with tries > 0 (e.g. minos-gen43+3.efi → +2-1)
      ▼
[3] Signed UKI (kernel + systemd-initrd + signed .cmdline pinning exact gen ID & root CID)
      │
      ▼
[4] systemd-initrd
      │ a. Auto-unlocks p2 (LUKS2 → XFS) via TPM2 (bound to PCR 7 only; falls back to the
      │    recovery key if PCR 7 changed; Rescue UKI excluded from TPM2)
      │ b. Mounts /mnt/state (XFS), replays journal
      │ c. Runs `uxp-boot`:
      │      - Loads device key & rollback watermark from /mnt/state
      │      - If UKI pins an already-admitted local generation (normal/fallback boot):
      │        resumes pinned generation directly from distd_store (works 100% offline)
      │      - If UKI pins a newly staged generation: verifies ML-DSA-65 publisher signature
      │        + rollback watermark, prefetches metadata closure (HAVE) if needed
      │      - Generates /run/uxp/os.erofs with `/<2 hex>/<cid>` redirects
      │      - Starts `@uxp-casd` over /mnt/state/cache/uxp/blobs
      │ d. Mounts tmpfs on /sysroot, OverlayFS(os.erofs::casd) on /sysroot/nix/store,
      │    bind-mounts /mnt/state/persist/current into /sysroot
      │ e. switch-root → /nix/store/...-nixos-system-minos/init
      ▼
[5] Stage 2 (systemd)
      │ Starts NetworkManager, uxp-agent, uxp-fs (/uxp), cosmic-greeter
      │ Reaches `boot-complete.target` → `systemd-bless-boot` renames +2-1 → blessed
      │ Unpins & allows GC of generation N-2
      ▼
[6] User Login (cosmic-greeter)
      │ User authenticates (password / FIDO2) → systemd-homed unlocks <user>.home (LUKS2)
      │ Starts COSMIC session, minos-launcher, cosmic-applet-uxp, uxp-mcp-bridge
      └─ On sleep/suspend: systemd-homed runs `luksSuspend`, wiping user home key from RAM
```

---

## 5. Atomic Updates, Kernel Updates & Boot Redundancy

OS and kernel updates are **atomic and reboot-only** (no live replacement of `/nix/store`):

### Update Flow (`N` → `N+1`)
1. **Publish on `builder`:** `builder` builds the NixOS closure (including its matching kernel + initrd + signed UKI), publishes the closure to `uxp://.../dev/<builder>/fs/os/gen/<N+1>`, signs the V3 release statement with an **offline ML-DSA-65 publisher key**, and signs the UKI with the **offline Secure Boot key**.
2. **Stage on Client:**
   - Client verifies the publisher signature and monotonic sequence number against its durable rollback watermark.
   - `distd_store` admits generation `N+1` (pinned alongside blessed generation `N`) and optionally pre-hydrates the boot-critical closure.
   - Client checkpoints mutable state via XFS reflink: `cp -a --reflink=always /mnt/state/persist/current /mnt/state/persist/gen-<N>`.
   - Client stages the new UKI atomically on the unjournaled FAT32 ESP:
     1. Write to `/boot/.staging/minos-gen<N+1>.tmp`
     2. `fsync(fd)`
     3. `rename()` → `/boot/EFI/Linux/minos-gen<N+1>+3.efi`
     4. `fsync(/boot/EFI/Linux)`
   - **Never overwrite or delete** blessed `minos-gen<N>.efi` before `N+1` is blessed.
3. **Reboot & Assess:**
   - If `N+1` fails (kernel panic, initrd error, failed health check, power loss) 3 times (see Boot assessment below), `systemd-boot` automatically boots `minos-gen<N>.efi`.
   - Because `minos-gen<N>.efi` pins generation `N`'s exact ID/CID in its signed `.cmdline`, `uxp-boot` mounts the locally retained generation `N` from `distd_store` **without triggering rollback watermark rejection** and **without needing network access** (blessed generations keep their boot-critical blobs hydrated and pinned).
   - Once `N+1` reaches `boot-complete.target`, `systemd-bless-boot` marks `minos-gen<N+1>.efi` permanent, unpins `N-1` in `distd_store`, and cleans up old ESP UKIs and `/persist/gen-<N-1>` reflinks.

### Persistent State Rollback

`persist/current/state-generation.json` records the generation that last ran on the state (`generation`) and the blessed generation it can be rolled back to (`rollback_to`). `uxp-boot` updates it in the initrd just before bind-mounting the state, so a candidate that fails earlier never counts as having touched it. The rollback watermark plays no part in this decision.

| Booting generation, compared with the record | Action |
| :--- | :--- |
| Same | Nothing. |
| Newer, recorded generation was blessed | Refresh `persist/gen-<recorded>` from `current` (superseding the checkpoint taken at staging, so nothing saved before the reboot is lost) and set `rollback_to`. |
| Newer, recorded generation was never blessed | Keep the earlier `rollback_to`. |
| Older, recorded generation was never blessed (failed update) | Restore `persist/gen-<rollback_to>`, once. The displaced state is kept as `persist/failed-<recorded>`; blessing keeps the two newest. |
| Older, recorded generation was blessed (deliberate boot from the menu) | Keep the current state. Blessing leaves the newer generation blessed and pinned, so it remains the default boot. |
| Record missing or unreadable | Keep the current state, log it, and start a new record. |

A restore writes a complete copy to `persist/.restore-staging`, syncs it, renames it to `.restore-ready`, moves `current` to `failed-<N>`, then renames `.restore-ready` to `current`. After power loss, a `.restore-ready` with no `current` is moved into place; otherwise it is discarded and the decision is taken again from the record.

### Boot assessment and automatic fallback

On a boot-counted entry, `boot-complete.target` (and with it blessing) requires `minos-boot-check.service`: the store daemon, the state volume and its bind mounts are mounted, the store reads, and `greetd` is active with the Wayland socket of the greeter's (or first-boot GUI's) compositor, or a graphical user session, unchanged for 30 s. It gives up after 5 minutes. No user login or network is needed, and time spent suspended is not counted.

`minos-boot-guard.service` reboots when `boot-complete.target` fails (any requirement, or emergency mode) or has no verdict after 15 minutes, so the boot counter reaches the previous generation unattended. It reboots only if systemd-boot counted this boot, it is one of the generation's three attempts, the generation is unblessed and the ESP holds a blessed older one. With a user logged in it does not reboot and the generation stays unblessed. In the initrd the same applies to emergency mode and hangs; a disk still waiting for its passphrase never leads to a reboot. Counted boots also reboot 60 s after a kernel panic (a panic before the initrd runs does so on any boot).

The journal is kept in `/mnt/state/journal` for up to a month or 256 MiB, so `journalctl -b -1` shows the previous boot. Why a boot failed is logged in `/mnt/state/boot-failures/generation-<N>.log`, which state rollback does not touch; the state the failed generation left behind is in `/mnt/state/persist/failed-<N>`.

### Ultimate Recovery Escape Hatch
- **LUKS2 Recovery Passphrase:** Enrolled alongside the TPM2 keyslot so firmware/BIOS updates that alter PCRs never brick the machine.
- **Self-Contained Rescue UKI (`minos-rescue.efi`):** Signed with the custom Secure Boot key, contains `xfs_repair`, `cryptsetup`, and `uxp-boot`, and is **excluded from TPM2 auto-unlock** (`tpm2-device=none`, and rescue boot extends PCR 7 before anything runs) so it requires the recovery passphrase to inspect or repair `/mnt/state`.

---

## 6. Security Analysis & Threat Model

| Attack Scenario | Primary Defense | Hardening Requirement |
| :--- | :--- | :--- |
| **Stolen powered-off device** *(NVMe pulled or Live USB booted)* | Outer XFS locked by LUKS2; TPM2 releases the key only for the same PCR 7 (see 6.1). User data double-locked by `systemd-homed` LUKS2 (password/FIDO2). | Keep Secure Boot enforcing with only the device keys; set a firmware password. Signed PCR 11 / `systemd-pcrlock` binding is **not implemented** (design: [key-protection.md](./key-protection.md), section 5). |
| **Evil Maid on unencrypted FAT32 ESP** *(kernel/initrd/cmdline tampering)* | Custom Secure Boot keys + signed UKIs (`systemd-stub` ignores external `cmdline` overrides under Secure Boot). | Keep Secure Boot signing private key **off the laptop**; exclude `minos-rescue.efi` from TPM2 auto-unlock; set `editor no` in `loader.conf`. Note that the device `db.key` is kept on the encrypted state volume so updates can be signed locally. |
| **Evil Maid UKI downgrade** *(replaying an older still-signed UKI)* | `distd` durable rollback watermark blocks older remote releases. | Update `dbx` when retiring vulnerable kernels: PCR 7 does not tell one image signed by the device `db` key from another. |
| **Physical access to sleeping laptop** *(cold boot / DMA / wake)* | `systemd-homed` (`luks`) runs `luksSuspend` on sleep, wiping user home & UXP keys from RAM. | Enable strict IOMMU (`iommu.strict=1`) against Thunderbolt/PCIe DMA; use TPM2 salted session encryption (`systemd-cryptenroll`) against SPI/LPC bus sniffing. |
| **Compromised `builder` or network MITM** | Explicit QUIC TLS / UXP ML-DSA-65 pinning (no TOFU). OS admission requires an offline ML-DSA-65 publisher signature + monotonic watermark (separate from UXP fetch tokens). | Keep OS publisher ML-DSA-65 private key separate from `builder`'s runtime host key. |
| **XFS disk corruption / local blob tampering** | `@uxp-casd` verifies every chunk's BLAKE3 hash against its verified Merkle tree node (`EIO` on mismatch); warm files served via sealed `memfd`s. | Fails closed (`EIO`), never executes tampered bytes. |
| **Compromised AI agent or userspace app** | Ephemeral `tmpfs` `/` + read-only `/nix/store`; Firefox, ArtCraft apps, and Flatpak apps are sandboxed (section 8.3); `uxp-keyd` (`User = uxp-key`) and `uxp-agent@<uid>` (`User = uxp-agent`) hold UXP keys outside the user's UID so raw private keys cannot be exfiltrated; remote device consents and pairings surface in the GNOME-style `uxp-consent-dialog` (shared across COSMIC and AgentShell, with 800 ms settle + pointer-only approval); agents have zero ambient access to `$HOME` and run behind holder-bound, caveated UXP leases in `uxp-mcp-bridge` with 1-click panic revoke. **Display-hijack boundary:** any unconfined process already running as the user's desktop UID that can hijack `cosmic-comp` can already read `$HOME` and user secrets directly, so consent runs in-session while `Ctrl+Alt+Shift+Esc` (`VT12`) serves as the out-of-band Fleet Diagnostic & Recovery Console. Harness shells/PTYs running unsandboxed as the user's UID remain inside that session boundary until confined under `minos-sandbox`. | Confine untrusted agent PTYs under `minos-sandbox` so they cannot access `$WAYLAND_DISPLAY`, `/run/uxp-approve/session.sock`, or `uxp-agent` control sockets. `sudo` asks for the password; the only passwordless actions are starting `minos-updater.service` and `minos-vault-escrow.service`. |

### 6.1 TPM 2.0 and Secure Boot are required

- `minos-install` stops before touching the disk unless the computer has a TPM 2.0 and UEFI firmware in Secure Boot Setup Mode, in which it enrolls the machine's own keys.
- At every start, `minos-check-platform.service` in the initrd stops before the disk is unlocked if there is no TPM 2.0 or Secure Boot is off, says so, and opens the firmware settings after two minutes. The rescue image does not check, and always asks for the recovery key.
- Sealing (PCR 7 only) happens at first boot, or with `sudo minos-reseal-tpm2`, only if `SecureBoot=1`, `SetupMode=0`, `PK` is this machine's `PK` and `db` contains this machine's `db` certificate. Missing variables count as not enforcing.
- If sealing fails at first boot, neither the setup nor the login screen starts, and the next boot tries again. The recovery key is only for later: when the firmware or its keys change, it is typed once, **which needs a physical keyboard** (the initrd has no on-screen keyboard).
- The installer's one-boot plaintext key on the ESP (`EFI/Linux/.firstboot-tpm2.key`) lets the first boot through. Its keyslot is wiped and the file removed at first boot once the disk is sealed, and only after the recovery key is verified to open a keyslot; otherwise it is kept and retried each boot. Until then, anyone with physical access to the ESP can unlock the disk.

---

## 7. Zero-Setup USB Installation, On-Device Secure Boot & Personal UXP Fabric OTA Updates

### 7.1 Dual-Key Cryptographic Separation & On-Device Secure Boot

MinOS cleanly separates **OS Release Authorship**, **UXP Fabric Administration**, and **Hardware-Local UEFI Secure Boot**:

1. **Dedicated `ML-DSA-65` OS Release Publisher Key (`~/.config/uxp/os-publisher/publisher.{seed,pub}`):**
   - Cryptographically distinct from the UXP Fabric Root / Admin key so that OS release publishing and personal UXP fabric administration remain independent trust roles (even when a single operator holds both key sets today).
   - Commits to `(generation, root_cid, canonical_uki_hash, timestamp)` under `minos-os-release-v1\0`.
2. **Per-Device UEFI Secure Boot Hierarchy (`/mnt/state/persist/current/var/lib/uxp/secure-boot`, `0700`):**
   - Generated **on the physical target machine during installation** (`uxp-boot init-device-sb`). Private `.key` files never leave the TPM2/LUKS2-encrypted XFS partition and are never placed on the unencrypted `/boot` ESP or installer USB.
   - Public `.auth`/`.esl`/`.cer` bundles are staged to `/boot/loader/keys/auto/` and `/boot/EFI/MinOS-Keys/`, and automatically enrolled into UEFI NVRAM when firmware is in **Setup Mode**.
   - During install and every subsequent OTA update, `uxp-boot` verifies the OS Release Publisher's `ML-DSA-65` signature and canonical `uki_hash` **first**, and **only then** locally PE-signs the verified UKI (`sbsign`) with the machine's own `db.key` before staging to `/boot/EFI/Linux/minos-gen<N>+3.efi`.
3. **Automatic UXP Hardware Vault Escrow (`home/.vault/hardware/<device_id>.json`):**
   - The 256-bit `8×8`-character LUKS2 Recovery Key and Secure Boot `PK`/`db` BLAKE3 fingerprints are recorded in `/mnt/state/persist/current/var/lib/uxp/hardware-vault.json` (`0600`) and automatically copied into the user's UXP fabric store (`uxp-boot escrow-secrets` / `minos-vault-escrow.service`) as soon as the machine pairs with the user's UXP fabric.
   - **Known weakness:** this copy is **not encrypted** beyond the connection that carries it. Every device that replicates `home/` can read the recovery key. The replacement is designed in [key-protection.md](./key-protection.md) and not implemented yet.

### 7.2 Personal UXP Fabric OS Repository Layout (`~/UXP-Shared/os`)

Updates are distributed directly over your personal UXP fabric (`~/UXP-Shared/os` -> `/uxp/dev/<publisher>/fs/os` and `uxp-agent` `home/os-repo`) with **zero external update URLs or web servers required**:

```text
~/UXP-Shared/os/
├── publisher.pub                      # Trusted 1,952-byte ML-DSA-65 OS Release Publisher public key
├── channels/
│   └── x86_64-linux/
│       └── stable.json                # ChannelHead embedding ML-DSA-65 SignedRelease
├── releases/
│   └── gen-<N>.json                   # ML-DSA-65 SignedRelease (gen, root_cid, canonical uki_hash, timestamp)
├── manifests/
│   └── <root_cid>.json                # GenerationManifest (deduplicated blob CIDs & sizes for delta pull + GC)
├── images/
│   └── <root_cid>.erofs               # Deterministic composefs EROFS metadata image (BLAKE3 == root_cid)
├── ukis/
│   ├── minos-gen<N>.efi               # Canonical unsigned UKI (locally PE-signed per machine after verification)
│   ├── minos-rescue.efi               # Canonical Rescue UKI (tpm2-device=none -> requires LUKS2 recovery key)
│   └── systemd-bootx64.efi            # Canonical UEFI bootloader (locally PE-signed per machine)
└── blobs/
    └── 00..ff/<blake3_cid>            # Deduplicated content-addressed store file blobs
```

### 7.3 Zero-Setup USB Appliance Workflow (openSUSE Aeon `tik` Style)

1. **Build the zero-setup `x86_64` USB installer ISO** (automatically generates `~/.config/uxp/os-publisher/publisher.{seed,pub}` on first run and publishes Generation 1 into `~/UXP-Shared/os`):
   ```bash
   ./scripts/build-installer.sh --out ./minos-installer-x86_64.iso --remote carlo@dsh-dev
   ```
2. **Plug into physical hardware & confirm once (`minos-tik`):**
   - Booting the USB stick auto-launches `minos-tik` on `tty1` (zero CLI flags, zero partitioning/user/URL forms).
   - Auto-detects the internal non-USB disk, asks for a single confirmation to deploy, uses **TPM 2.0 + 256-bit Recovery Key**, generates on-device Secure Boot keys, locally PE-signs Generation 1, enrolls the keys in the firmware, and prompts to remove the USB stick and reboot.
   - Works with a keyboard or a touchscreen. With a touchscreen the buttons are finger-sized, a keypad types the end of the recovery key, and the disk is erased only after a two-second hold. The keypad needs a console of at least 100x43 characters; the rescue shell needs a keyboard.
3. **First-Boot Graphical Onboarding & Vault Escrow:**
   - Boot #1 seals TPM 2.0 PCR 7 (6.1), wipes the one-boot transition keyslot before `greetd` starts, and opens COSMIC first-boot onboarding (`minos-launcher --first-boot`) to create the user's LUKS2-encrypted `systemd-homed` `.home` account.
   - Upon signing in, 1-click **Pairing Mode** joins the user's personal UXP fabric and immediately escrows `hardware-vault.json` into `.vault/hardware/<device_id>.json`.
4. **Publish future OS updates (`N+1`) over your personal UXP fabric:**
   ```bash
   ./scripts/publish-update.sh --gen 2 --remote carlo@dsh-dev
   ```
   Paired MinOS machines discover the new generation automatically over `uxp-agent.sock` / `/uxp` (`minos-updater.timer` or **Settings > System > Updates**), verify the OS Release Publisher's `ML-DSA-65` signature, delta-fetch only changed CAS blobs, reflink-checkpoint `/persist/gen-<N>`, locally PE-sign the UKI with their own `db.key`, and stage `/boot/EFI/Linux/minos-gen<N+1>+3.efi` for atomic activation on next reboot.

---

## 8. Browser Policies and Applications

### 8.1 Firefox policies

Firefox reads exactly one policy file on Linux: if `/etc/firefox/policies/policies.json` exists, it
is used **instead of** `distribution/policies.json` inside the package (no merging). The store is
read-only, so MinOS provides two layers:

1. **Image build time:** `minos.browser.policies` (or `programs.firefox.policies`), merged over the
   MinOS defaults (telemetry and studies off, no default-browser prompt, no sponsored content).
2. **Running system:** root-owned `*.json` files, each `{"policies": {…}}`, in
   `/mnt/state/persist/current/etc/minos/firefox-policies.d/` (bare metal) or
   `/etc/minos/firefox-policies.d/` (VMs, lost at reboot). `minos-firefox-policies.service` merges
   them in name order into `/run/minos-firefox/policies.json`, which the `/etc` path links to. Apply
   with `sudo systemctl restart minos-firefox-policies` and restart Firefox. Objects merge key by
   key, arrays and values are replaced, and invalid files are skipped with a journal message.
   `about:policies` shows the result.

This is a local mechanism, not device management: nothing distributes or attests these files. On
bare metal they are part of `persist/current`, so update checkpoints and rollback include them.

No extension is installed by default. To add uBlock Origin, an administrator can supply an
`ExtensionSettings` policy (it downloads from addons.mozilla.org).

Firefox is nixpkgs' build inside the MinOS sandbox (section 8.3), not Flathub's. Flatpak denies
user namespaces inside its sandbox, which Firefox's content sandbox uses; our wrapper leaves them,
so Firefox confines its content processes as it would unwrapped. The image build also works offline
at first boot and keeps the two policy layers above. The cost: security updates arrive with OS
generations, not on Flathub's schedule.

### 8.2 Flatpak

`minos-flathub.service` adds the Flathub remote once the network is reachable and retries until it
succeeds. On bare metal `/var/lib/flatpak` and `/var/lib/flatpak-cache` are bind mounts from
`/mnt/state/flatpak{,-cache}`, outside `persist/current`: apps are neither copied into update
checkpoints nor reverted by rollback.

A system-wide override of every app, put back at each boot
(`/var/lib/flatpak/overrides/global`), removes what manifests commonly ask for: all file system
access except `~/Downloads`, X11, the unfiltered session and system buses, the SSH and GnuPG
agents, all devices except the GPU, debugging and Bluetooth, and talking to `org.freedesktop.Flatpak`,
`systemd1`, the permission store, the Secret Service and gvfs. Network, Wayland, PulseAudio, CUPS
and the portals remain. Other bus names a manifest asks for also remain.

Later layers win, in this order: the MinOS override, a system override for one app, the user's
override for all apps, the user's override for one app. To relax one app, and to undo it:

```bash
flatpak override --user --filesystem=home org.example.App
flatpak override --user --device=all org.example.App
flatpak override --user --reset org.example.App
```

### 8.3 App sandbox

`nixos/lib/sandbox-app` wraps a package in bubblewrap. The wrapper replaces the package: its
programs, desktop entries, icons and MIME types are what gets installed, and the unsandboxed
programs are not on `$PATH`. It is used for Firefox and the ArtCraft apps, including `<app>-cli`.

Every sandbox has its own mount, PID, IPC, UTS and network namespace (Firefox shares the network),
`no_new_privs`, a cleared environment, a read-only `/nix/store`, a few `/etc` files and a private
home kept in `~/.local/share/minos-apps/<app id>`. The session bus goes through `xdg-dbus-proxy`
(portals, notifications, the app's own names); there is no system bus. The Wayland socket carries a
security context (`security-context-v1`), so cosmic-comp withholds screen capture, layer-shell,
virtual keyboard and clipboard-manager protocols. `uxp-agent.sock`, the `minosd` token, `minos-mcp`,
`/uxp` and `~/.ssh` are not there.

Files come in two ways. The file chooser portal, and file names on the command line (double click,
"open with"), go through the document portal, which gives one app access to one file. A
command-line run (`<app>-cli`) instead gets copies of the files it names, in otherwise empty
directories at the same paths, and only the named paths are copied back. A directory named on the
command line (`--root DIR`) is shared read-write, except the home directory, its dot directories
and `/uxp`.

| App | Can reach |
|---|---|
| Firefox | Network including host loopback, `~/Downloads` (read-write), PulseAudio (playback and microphone), GPU, security keys present when it started, cameras through the portal |
| ArtCraft GUI | GPU, the CUPS socket if printing is enabled, files opened through the portal |
| ArtCraft CLI | GPU, the files and directories it names |

Not sandboxed: the COSMIC shell and settings, the terminal, file manager, text editor, media player
and store, the MinOS components, and AgentShell's Chromium, mpv and yt-dlp.

Limits:

- There is no seccomp filter, and apps can create user namespaces (Firefox needs to), so the kernel
  attack surface is not reduced.
- PulseAudio access includes recording without a prompt.
- A program that knows the store path of an unsandboxed app can still run it; that needs code
  execution outside a sandbox already.
- `<app>-cli` cannot see files named only inside a script or an MCP request, unless their
  directory is given with `--root`.
- Each launch of an ArtCraft app is its own sandbox, so it cannot pass files to a running window.
  Firefox extensions cannot reach native messaging hosts.
- Live control from `uxp-mcp-bridge` is forwarded only for PhotoCraft, the one app that implements
  the bridge's token. VectorCraft 0.24's control server has no authentication (MinOS's session
  environment would have opened it to any local process), WordCraft expects a key of its own and
  PdfCraft a `--control` file.

## 9. Service sandboxing

The units MinOS defines start from one of the sets in `nixos/lib/sandbox.nix` and state their
exceptions beside their definition. `nixos/tests/service-sandbox.nix` holds each unit under an
exposure limit (`systemd-analyze security`) and checks that they still work.

Deliberately weaker:

- `minos-boot-check`, `minos-boot-guard`: seccomp and privilege restrictions at most. A sandbox
  that fails to set up here would roll back or strand a good generation.
- `minos-updater`, `minos-bless-boot`: keep the capabilities and the setgid bits that faithful
  `persist/` checkpoints need.
- `uxp-fsd`: none. It mounts `/uxp` for the session with the setuid `fusermount3`.
- Initrd units, `uxp-casd` (started there) among them: none.

### 9.1 uxp-agent

`uxp-agent` listens on the network as the user. Commands a paired device runs after consent are its
children, so the unit's sandbox is theirs too.

| It needs | It gets |
|---|---|
| `~/.config/uxp`, `~/UXP-Shared`, the files exec'd commands work on | `$HOME` writable, except as below |
| Control socket, Wayland socket (`wl-copy`, `wl-paste`), PipeWire (`pw-cat`, `pactl`) | `$XDG_RUNTIME_DIR` |
| QUIC on UDP 7443-7465, pairing multicast, interface discovery | IPv4, IPv6, netlink |
| Notifications, media keys, handed-off links | a session bus proxy (`uxp-agent-bus`) that only passes `org.freedesktop.Notifications`, MPRIS players and the portal's `OpenURI` |
| Battery status, `/run/minos/uxp-pairing-peers` | the file system, read-only |

Hidden from it: `~/.ssh`, `~/.gnupg`, browser profiles (Firefox, Chromium, Flatpak apps),
keyrings, `~/.config/minos`, the session bus and the user manager. Read-only: shell startup files,
autostart, systemd user units, `~/.config/{cosmic,fish,environment.d}`, desktop entries, D-Bus
services and `~/.local/bin`.

For exec'd commands this means: no `sudo` or other setuid programs, no `systemctl --user` or
`systemd-run`, a private `/tmp`, no device nodes (GPU, camera, USB), and none of the paths above.
Builds, scripts, JITs and nested sandboxes work.

This limits damage; it does not confine a hostile agent or command. It can still read the agent's
own keys and the rest of `$HOME`, drive the desktop over Wayland, use the other sockets in
`$XDG_RUNTIME_DIR` (PipeWire, `minosd`, `uxp-mcp-bridge`), and replace a startup file that did not
exist, or was saved again, since the agent started.

## 10. SELinux (log-only)

`minos.selinux.enable` adds a second barrier around what bubblewrap already confines, for the day a
sandbox has a hole. The bare-metal image turns it on. It only logs what it would refuse
(`journalctl -b -g 'avc: +denied'`) until `minos.selinux.enforcing` is set as well; that waits for real
hardware, real agent sessions and labels inside `systemd-homed` volumes. The policy is our
own and small (`nixos/modules/selinux/policy.py`); no distribution policy is used.

| Domain | Who | May |
|---|---|---|
| `os_t` | everything else, COSMIC and the user's own programs included | do anything |
| `agent_t` | whatever runs inside an agent sandbox | use its workspace and private home, `/nix/store`, `/etc`, and `minosd-agent.sock` |
| `app_t` | Firefox and the ArtCraft apps | use files in the home directory that its sandbox shows it, but not `~/.ssh`, `~/.gnupg`, MinOS's own directories or agents' workspaces |

Neither confined domain may trace or signal programs outside it, control services, or hold
capabilities outside a user namespace of its own. bubblewrap
enters the domain (`--exec-label`). The store has one label, given as a mount option by the initrd, so
the EROFS image holds none; `minos-sandbox` labels an agent's directories when it first starts there.

The stock kernel already has SELinux. systemd is nixpkgs' variant built with it, from the binary
cache. Startup of a COSMIC VM took 23.2 s without and 23.6 to 25.4 s with it (three runs each).

Limits:

- Network sockets, abstract Unix sockets included, are not covered: an agent outside its network
  namespace reaches the loopback and the LAN.
- `os_t` is not confined, so this protects nothing from an ordinary program of the user.
- Flatpak apps run in `os_t`.
- User accounts live in `systemd-homed` volumes. Labels inside them are untested.

The VM tests run with it in log-only mode, and as `*-selinux-enforcing` flake checks enforcing. They
fail if anything in `os_t` is refused, or if a program asks for a class the policy does not declare. The enforcing agent test also runs the break-out attempts
without the sandbox: SELinux alone stops all but the five that use the network.
