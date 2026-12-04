# MinOS System, Storage, Boot & Security Architecture

This document specifies the low-level OS architecture for **MinOS** — a NixOS-based, COSMIC-based, UXP-native, AI-native Linux desktop distribution. For desktop UX, launcher, voice, and MCP agent architecture, see [ux-architecture.md](./ux-architecture.md).

---

## 1. Core Architectural Principles

1. **Impermanent, Stateless Root:** `/` is an ephemeral `tmpfs` rebuilt on every boot from `/nix/store` and a minimal persistent state directory (`/persist`).
2. **Lazy, Verified `/nix/store`:** Store closures are transported over authenticated QUIC (`distd` / UXP-STORE) into a shared persistent CAS (`distd_store`, ADR-0009 CDC chunk trees) and mounted read-only via `OverlayFS` over an `EROFS` metadata image and a passthrough-capable FUSE CAS daemon (`@uxp-casd`).
3. **Minimal Two-Partition Layout:** One `FAT32` EFI System Partition (ESP) for signed boot artifacts and one big `LUKS2`-encrypted `XFS` partition for all persistent machine state, CAS blobs, and user profiles.
4. **Two-Tier Encryption:** Machine state and OS cache auto-unlock unattended at boot via **TPM2** (bound to Secure Boot + UKI PCRs) so the system boots cleanly into `cosmic-greeter`, while user data and personal UXP keys remain sealed inside per-user **`systemd-homed` LUKS2** volumes until login (and lock on suspend).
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
        │   └── gen-42/                                (XFS reflink checkpoint taken before switching to gen 43)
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
                                  └── Warm reads: FUSE_PASSTHROUGH backing FD (or sealed memfd ≤16 MiB) → XFS (depth 0)
```

### Critical Kernel Invariants

1. **Data-Only Lower Layer (`::`):** OverlayFS must mount with `lowerdir=<erofs>::<cas>` (Linux 6.5+). Using a single `:` exposes the `00/`..`ff/` CAS shard directories in `/nix/store`.
2. **Maximum Stack Depth = 2:** `OverlayFS` (2) over `FUSE_PASSTHROUGH` (1) requires a depth-0 backing filesystem (`XFS`/`ext4`). Never place `/mnt/state/cache/uxp` on another stacked filesystem.
3. **No `fs-verity` on FUSE:** OverlayFS `verity=require` cannot be used over FUSE-backed data files. Integrity is enforced by `@uxp-casd` verifying every chunk's BLAKE3 digest against its authenticated Merkle tree node before serving bytes (`EIO` on mismatch).
4. **Sealed `memfd`s for Warm Snapshots:** In `distd_client::mount`, warm resident files up to 16 MiB are copied into write/resize/seal-locked Linux `memfd`s (`F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL`) before registering `FUSE_PASSTHROUGH` backing IDs, preventing local mutation of CAS bytes behind an open FD.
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
      │ systemd-stub measures UKI sections into TPM2 PCR 11
      ▼
[4] systemd-initrd
      │ a. Auto-unlocks p2 (LUKS2 → XFS) via TPM2 (bound to PCR 7 + signed PCR 11 policy;
      │    falls back to recovery passphrase if PCRs changed; Rescue UKI excluded from TPM2)
      │ b. Mounts /mnt/state (XFS), replays journal
      │ c. Runs `uxp-boot`:
      │      - Loads device key & rollback watermark from /mnt/state
      │      - If UKI pins an already-admitted local generation (normal/fallback boot):
      │        resumes pinned generation directly from distd_store (works 100% offline)
      │      - If UKI pins a newly staged generation: verifies Ed25519 publisher signature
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
1. **Publish on `builder`:** `builder` builds the NixOS closure (including its matching kernel + initrd + signed UKI), publishes the closure to `uxp://.../dev/<builder>/fs/os/gen/<N+1>`, signs the V3 release statement with an **offline Ed25519 publisher key**, and signs the UKI with the **offline Secure Boot key**.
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
   - If `N+1` fails (kernel panic, initrd error, network down, power loss) 3 times, `systemd-boot` automatically boots `minos-gen<N>.efi`.
   - Because `minos-gen<N>.efi` pins generation `N`'s exact ID/CID in its signed `.cmdline`, `uxp-boot` mounts the locally retained generation `N` from `distd_store` **without triggering rollback watermark rejection** and **without needing network access** (blessed generations keep their boot-critical blobs hydrated and pinned).
   - Once `N+1` reaches `boot-complete.target`, `systemd-bless-boot` marks `minos-gen<N+1>.efi` permanent, unpins `N-1` in `distd_store`, and cleans up old ESP UKIs and `/persist/gen-<N-1>` reflinks.

### Ultimate Recovery Escape Hatch
- **LUKS2 Recovery Passphrase:** Enrolled alongside the TPM2 keyslot so firmware/BIOS updates that alter PCRs never brick the machine.
- **Self-Contained Rescue UKI (`minos-rescue.efi`):** Signed with the custom Secure Boot key, contains `xfs_repair`, `cryptsetup`, and `uxp-boot`, and is **explicitly excluded from the TPM2 PCR 11 auto-unlock policy** so it requires the recovery passphrase to inspect or repair `/mnt/state`.

---

## 6. Security Analysis & Threat Model

| Attack Scenario | Primary Defense | Hardening Requirement |
| :--- | :--- | :--- |
| **Stolen powered-off device** *(NVMe pulled or Live USB booted)* | Outer XFS locked by LUKS2 + TPM2 (PCR 7 + signed PCR 11). User data double-locked by `systemd-homed` LUKS2 (password/FIDO2). | Remove third-party (Microsoft) Secure Boot keys where hardware allows; bind TPM2 with `systemd-pcrlock` / signed PCR 11. |
| **Evil Maid on unencrypted FAT32 ESP** *(kernel/initrd/cmdline tampering)* | Custom Secure Boot keys + signed UKIs (`systemd-stub` ignores external `cmdline` overrides under Secure Boot). | Keep Secure Boot signing private key **off the laptop**; exclude `minos-rescue.efi` from TPM2 auto-unlock; set `editor no` in `loader.conf`. |
| **Evil Maid UKI downgrade** *(replaying an older still-signed UKI)* | `distd` durable rollback watermark blocks older remote releases. | Revoke old PCR 11 phase signatures (or update `dbx`) when retiring vulnerable kernels. |
| **Physical access to sleeping laptop** *(cold boot / DMA / wake)* | `systemd-homed` (`luks`) runs `luksSuspend` on sleep, wiping user home & UXP keys from RAM. | Enable strict IOMMU (`iommu.strict=1`) against Thunderbolt/PCIe DMA; use TPM2 salted session encryption (`systemd-cryptenroll`) against SPI/LPC bus sniffing. |
| **Compromised `builder` or network MITM** | Explicit QUIC TLS / UXP Ed25519 pinning (no TOFU). OS admission requires an offline Ed25519 publisher signature + monotonic watermark (separate from UXP fetch tokens). | Keep OS publisher Ed25519 private key separate from `builder`'s runtime host key. |
| **XFS disk corruption / local blob tampering** | `@uxp-casd` verifies every chunk's BLAKE3 hash against its verified Merkle tree node (`EIO` on mismatch); warm files served via sealed `memfd`s. | Fails closed (`EIO`), never executes tampered bytes. |
| **Compromised AI agent or userspace app** | Ephemeral `tmpfs` `/` + read-only `/nix/store`; agents have zero ambient access to `$HOME` and run behind holder-bound, caveated UXP leases in `uxp-mcp-bridge` with 1-click panic revoke in `cosmic-applet-uxp`. | Unprivileged persistence is confined to the active user's `.home` volume while logged in. |

---

## 7. Implementation Status vs. Bare-Metal Roadmap

| Layer | Implemented & Verified Today | Next Steps for Bare-Metal Stage B |
| :--- | :--- | :--- |
| **Store & CAS** | `distd_store` shared redb CAS, ADR-0009 chunking, atomic generations & GC pins, `uxp::Service` (`HAVE`/`GET`/`PUT`), `OverlayFS(EROFS :: FUSE)` + `FUSE_PASSTHROUGH` + sealed `memfd`s (Linux-validated). | Package persistent `@uxp-casd` + `uxp-boot` for `systemd-initrd`. |
| **NixOS Boot** | `distd` QUIC → `distd-snix` → Snix `virtiofs` boots MinOS (`minos-distd-boot-proof`); interactive COSMIC VM on Apple Silicon HVF (`desktop-hvf.nix`). | Add `systemd-repart` / `disko` module (ESP + LUKS2/XFS), UKI builder (`lanzaboote` / `systemd-boot` + boot counting), TPM2 PCR 7+11 enrollment, and `systemd-homed` NixOS module. |
| **UXP Fabric & Desktop** | `minos-launcher`, `cosmic-applet-uxp`, `uxp-mcp-bridge`, NixOS modules (`cosmic`, `uxp-desktop`, `craft-apps`). | Replace simulated `/uxp` tmpfiles tree with live `uxp-core` transport/capability listener, `uxp-agent`, and `uxp-fs`. |
