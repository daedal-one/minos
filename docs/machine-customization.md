# MinOS Per-Machine Configuration, Kernel Addons & System Extensions

**Status:** core implementation complete & unit-tested in `uxp-boot` (VM integration tests and
kernel/Mesa search-path wiring for `firmware`/`kernel_modules`/`opengl_driver` exports still
pending), 2026-12-26.
This document specifies how MinOS supports per-machine customization without reintroducing
on-device Nix evaluation or a mutable `/etc/nixos/configuration.nix`, while preserving the
verified-boot, impermanent-root, and atomic-rollback guarantees of
[system-architecture.md](./system-architecture.md).

---

## 1. Problem & Boundaries

MinOS ships as a publisher-signed, read-only `/nix/store` image (`nix.enable = false`) with an
ephemeral `tmpfs` root (`/`) and a small persisted state tree (`/mnt/state/persist/current`). That
model removes configuration drift and on-device build complexity, but leaves three real per-machine
needs unaddressed:

| Need | Today | Target |
|---|---|---|
| Everyday machine identity & locale (`hostname`, timezone, locale, keymap, printers, udev/sysctl drop-ins) | Hardcoded in image (`networking.hostName = "minos"`) or lost on reboot; only 5 paths are bind-mounted in `initrd.rs` | Persisted under `persist/current`, managed by standard COSMIC Settings / `systemd-*d` tools, checkpointed and rolled back with updates |
| Per-machine kernel parameters (GPU/ACPI/NVMe/sleep quirks) | Impossible without a custom OS build; UKI `.cmdline` is signed and `systemd-boot` sets `editor no` | Locally PE-signed `systemd-stub` `.addon.efi` built via `minos-kargs` with a strict denylist on boot-identity and security flags |
| Optional hardware drivers & system packages (e.g. NVIDIA, printing/CUPS, Tailscale, vendor tools) | Must be baked into the base image or a separate OS channel | Publisher-signed, read-only EROFS system extensions (`minos-ext`) mounted as extra lower layers of `/nix/store` (like `systemd-sysext`, not a general package manager) |

### Explicit Non-Goals
- **No on-device Nix or `configuration.nix`.** Machines never evaluate Nix expressions or mutate
  `/nix/store`.
- **No general-purpose system package manager.** `minos-ext` has no dependency solver, no mutable
  overlay over `/`, and no ability for an extension to shadow or replace base OS store paths.
  Desktop applications continue to use **COSMIC Store / Flatpak** (`minos.appStore`).
- **No weakening of Secure Boot or TPM 2.0.** All three mechanisms preserve enforcing Secure Boot,
  publisher-signed OS admission, and unattended boot-counted rollback.

---

## 2. Spec 1: Persistent Per-Machine Configuration

### 2.1 Why two persistence mechanisms are needed

In [crates/uxp-boot/src/initrd.rs](../crates/uxp-boot/src/initrd.rs), `uxp-boot` currently
bind-mounts five paths from `/mnt/state/persist/current` into `/sysroot`:
- `/etc/machine-id`
- `/var/lib/uxp`
- `/etc/NetworkManager/system-connections`
- `/var/lib/systemd/home`
- `/var/lib/bluetooth`

Extending this to other `/etc` files runs into a Linux VFS constraint: `systemd-hostnamed`,
`systemd-timedated`, and `systemd-localed` update `/etc/hostname`, `/etc/localtime`,
`/etc/locale.conf`, and `/etc/vconsole.conf` by writing a temporary file in `/etc` and calling
`rename()` (or `unlink()` + `symlink()` for `/etc/localtime`). A single-file bind mount rejects
`rename()` / `unlink()` with `EBUSY`.

Therefore, persisted machine configuration is split into two classes:

1. **Directory bind mounts** (initrd, in `uxp-boot`): atomic renames *inside* the directory work
   natively.
2. **Restored & synced single files** (initrd restore + stage-2 `systemd.paths` sync): copied from
   `persist/current/etc/` into the ephemeral `/etc` before stage-2 daemons start, and atomically
   synced back to `persist/current/etc/` whenever modified.

### 2.2 Persisted Paths

#### Class A — Directory bind mounts (initrd)

| Path | Purpose | Notes |
|---|---|---|
| `/etc/machine-id` | Existing | File bind mount (immutable after first boot) |
| `/var/lib/uxp` | Existing | Hardware trust, SB keys, UXP state |
| `/etc/NetworkManager/system-connections` | Existing | Saved Wi-Fi / Ethernet / VPN profiles |
| `/var/lib/systemd/home` | Existing | `systemd-homed` identities |
| `/var/lib/bluetooth` | Existing | Paired Bluetooth devices |
| `/etc/minos` | Machine-local MinOS config | Holds `publisher.pub`, `repositories.json` (added by the user), `update-sources.conf`, `firefox-policies.d/`, `kargs.json`, `extensions.json`, and `udev-rules.d/` + `sysctl.d/` drop-ins projected into `/run/udev/rules.d` and `/run/sysctl.d` (never bind-mounted over NixOS's `/etc/udev/rules.d` or `/etc/sysctl.d` symlinks) |

#### Class B — Single-file `/etc` config (boot restore + sync-back)

| Path | Managed by | Seed default (if absent in `persist/current`) |
|---|---|---|
| `/etc/hostname` | `hostnamectl` / COSMIC Settings | Auto-assigned from the device on first boot (e.g., `minos-<model-or-short-id>` derived from DMI product name / `machine-id`, sanitized to a valid DNS label), persisted immediately and editable later |
| `/etc/localtime` | `timedatectl` / COSMIC Settings | Symlink to `/etc/zoneinfo/UTC` (configured later in COSMIC Settings, not during first-boot onboarding) |
| `/etc/locale.conf` | `localectl` / COSMIC Settings | `LANG=en_US.UTF-8` |
| `/etc/vconsole.conf` | `localectl` / COSMIC Settings | `KEYMAP=us` (configured later in COSMIC Settings, not during first-boot onboarding) |

### 2.3 NixOS Module Changes (`nixos/modules/machine-config.nix`)

NixOS's `setup-etc.pl` normally creates `/etc/static` symlinks for `hostname`, `localtime`,
`locale.conf`, and `vconsole.conf`. On bare-metal MinOS:
- Disable static NixOS management of those four paths (`networking.hostName = lib.mkForce ""`,
  `time.timeZone = lib.mkForce null`, `i18n.defaultLocale` / `console.keyMap` seeded rather than
  symlinked to `/etc/static`), while keeping `zoneinfo` and `i18n.supportedLocales` in the image.
- Ship `minos-persist-etc-restore.service` (or perform the restore directly in `uxp-boot` initrd
  before `switch-root`) so `systemd-hostnamed`, `systemd-timedated`, `systemd-localed`, and
  `greetd` see the persisted values from boot start.
- Ship `minos-persist-etc-sync.{path,service}` (sandboxed with `sandbox.strict` +
  `ReadWritePaths = [ "/mnt/state/persist/current/etc" ]`) watching `/etc/{hostname,localtime,locale.conf,vconsole.conf}`
  and atomically writing updates back to `/mnt/state/persist/current/etc/`.
- Because all of these live under `persist/current`, existing XFS reflink checkpoints and failed-update
  state rollback in [system-architecture.md](./system-architecture.md#persistent-state-rollback) cover
  them automatically.

### 2.4 Security & Limits
- All persisted system config paths are `root:root` (`0755` dirs, `0644` files unless stricter);
  unprivileged users and sandboxed apps/agents cannot write to them.
- `udev` rules and `sysctl.d` can affect hardware access and kernel tunables, so modifying them
  requires `sudo` (password-authenticated per `security.sudo.wheelNeedsPassword = true`).

---

## 3. Spec 2: Signed `.addon.efi` for Per-Machine Kernel Parameters

### 3.1 Mechanism

`systemd-stub` (already used by [release-builder.nix](../nixos/lib/release-builder.nix) to build
MinOS UKIs) natively loads PE-signed `.addon.efi` files whose `.cmdline` section is appended to the
UKI's `.cmdline` at boot. Because Secure Boot is enforcing with the machine's own `db` certificate
and `db.key` lives on encrypted `/mnt/state/persist/current/var/lib/uxp/secure-boot/`, the machine
can locally assemble and PE-sign a single local kernel-args addon without weakening Secure Boot or
enabling the `systemd-boot` editor (`editor no` stays enforced).

### 3.2 Source of Truth & CLI (`minos-kargs`)

Canonical state lives in `/mnt/state/persist/current/etc/minos/kargs.json` (root-owned `0644`,
checkpointed with `persist/`):

```json
{
  "schema": 1,
  "params": [
    "amdgpu.sg_display=0",
    "mem_sleep_default=deep"
  ]
}
```

CLI (thin wrapper around `uxp-boot kargs`, requires `sudo`):
- `sudo minos-kargs list` — print active persisted parameters and currently booted `/proc/cmdline`.
- `sudo minos-kargs append <param>...` — validate against policy, update `kargs.json`, rebuild and
  PE-sign `minos-local.addon.efi`, and atomically stage it on `/boot`.
- `sudo minos-kargs remove <param>...` — remove matching parameter(s) and rebuild/remove the addon.
- `sudo minos-kargs clear` — empty `kargs.json` and remove `minos-local.addon.efi` from `/boot`.

Changes take effect on the next reboot.

### 3.3 Security Guardrails (Denylist + First-Value-Wins)

Because `systemd-stub` appends addon parameters *after* the UKI's `.cmdline`, two independent
controls are required:

1. **Signing-time denylist in `uxp-boot kargs`:** Refuse to build or sign an addon containing any
   parameter matching:
   - Boot / OS identity: `init=*`, `rdinit=*`, `root=*`, `rootflags=*`, `minos.*`, `rd.*`
   - Security / MAC / lockdown: `selinux=*`, `enforcing=*`, `lsm=*`, `lockdown=*`, `apparmor=*`,
     `module.sig_enforce=*`, `iommu=off`, `intel_iommu=off`, `amd_iommu=off`
   - Debug / shell / unit overrides: `systemd.unit=*`, `systemd.debug-shell*`,
     `systemd.confirm_spawn*`, `systemd.setenv=*`, `systemd.mask=*`, `systemd.wants=*`,
     `single`, `S`, `s`, `1`, `emergency`, `rescue`, `break*`
   - Control characters, newlines, or unbalanced quotes.
2. **Initrd hardening in [crates/uxp-boot/src/cmdline.rs](../crates/uxp-boot/src/cmdline.rs):**
   Change `parse_cmdline()` so duplicate `minos.gen`, `minos.cid`, `minos.state`, or
   `minos.offline_fallback` tokens are **rejected** (or strictly first-value-wins from the UKI's
   leading cmdline). Today `parse_cmdline()` uses last-value-wins in a loop; changing it to reject
   duplicates ensures that even a hand-signed addon cannot spoof the pinned generation or root CID.

### 3.4 Rescue Isolation & Boot-Counting Interaction

`systemd-stub` supports two addon locations on the ESP:
- **Global:** `/boot/loader/addons/*.addon.efi` — applied to *every* UKI, including `minos-rescue.efi`.
- **UKI-specific:** `/boot/EFI/Linux/<uki>.efi.extra.d/*.addon.efi` — applied *only* to that UKI.

A bad local kernel parameter must **never** break `minos-rescue.efi`.

- **Preferred placement:** Stage `minos-local.addon.efi` into the per-UKI `.extra.d/` directory for
  normal UKIs (`minos-gen<N>.efi.extra.d/minos-local.addon.efi`) and **never** for
  `minos-rescue.efi`.
- **Verification item before implementation:** Confirm against the pinned `pkgs.systemd` version
  whether `systemd-stub` strips `systemd-boot`'s boot-count suffix (`+3`, `+2-1`) when resolving
  `<uki>.extra.d/`.
  - If yes: stage at `minos-gen<N>.efi.extra.d/minos-local.addon.efi` (and re-sync on every
    `minos-updater pull`).
  - If no: either stage under both `minos-gen<N>+*.efi.extra.d` (cleaned up on bless) or use a
    global addon only if `minos-rescue.efi` is built with a stub/config that ignores global addons.

### 3.5 TPM2 / PCR Interaction

- Today MinOS seals the LUKS2 disk key and `uxp-keyd` secrets to **PCR 7** (Secure Boot policy).
  Because `minos-local.addon.efi` is signed by the machine's existing `db.key`, PCR 7 does not
  change when kernel parameters are edited.
- Under the planned PCR 11 binding in [key-protection.md](./key-protection.md) (section 5),
  `systemd-stub` measures the UKI's own sections into **PCR 11** and addon `.cmdline` sections into
  **PCR 12**, so local kernel addons do not invalidate publisher-signed PCR 11 policies.

---

## 4. Spec 3: System Extensions (`minos-ext`)

### 4.1 Design: `systemd-sysext` Semantics on MinOS's EROFS + CAS Stack

Standard `systemd-sysext` mounts an OverlayFS over `/usr` and `/opt`. On NixOS-based MinOS,
packages live in `/nix/store` and `/usr` is nearly empty, so a `/usr` overlay cannot carry NixOS
packages. Moreover, `/nix/store` is already mounted at Linux's maximum VFS stack depth (`2`):

```text
OverlayFS (depth 2) -> EROFS (depth 0) :: FUSE_PASSTHROUGH (@uxp-casd, depth 1) -> XFS (depth 0)
```

We cannot stack a second OverlayFS on top of `/nix/store`. Instead, OverlayFS natively supports
multiple read-only metadata lower layers sharing the same data-only (`::`) CAS layer:

```text
/nix/store ──► OverlayFS (ro, metacopy=on, redirect_dir=on,
                 lowerdir=/run/uxp/os.erofs:/run/uxp/ext-1.erofs:/run/uxp/ext-2.erofs::/run/uxp/cas)
                 ├── Lower 0: Base OS EROFS (/run/uxp/os.erofs)   ← highest precedence
                 ├── Lower 1..K: Verified Extension EROFS images   ← additive only
                 └── Data-only (`::`): @uxp-casd (BLAKE3-verified CAS blobs on XFS)
```

Key properties of this layout:
- **VFS stack depth stays 2** regardless of how many extensions are mounted.
- **Base OS cannot be shadowed:** Because `os.erofs` is Lower 0 (topmost), an extension can only
  *add* `/nix/store/<hash>-<name>` paths; it can never override a base OS binary or library.
- **Zero duplicate blobs:** Extension files live in `/mnt/state/cache/uxp/blobs` alongside base OS
  blobs, deduplicated by BLAKE3 CID and verified on every read by `@uxp-casd`.
- **Single trust root:** Extensions are signed by the same offline ML-DSA-65 `publisher.pub` key as
  OS releases (under a distinct domain separator, `minos-os-extension-v2\0`). No separate extension
  publisher key is introduced.
- **Reboot-only, rare-use escape hatch:** All extensions activate strictly on reboot (no live
  hot-attach). They are intended to be rare (e.g., proprietary drivers or unusual hardware/system
  needs), not a routine way to install software.

### 4.2 Extension Format & Repository Layout

Extensions are published into the existing personal UXP fabric OS repository (`~/UXP-Shared/os`)
alongside OS releases:

```text
~/UXP-Shared/os/
├── extensions/
│   └── x86_64-linux/                    # also x86_64-linux-v3/ and any/, see 4.7
│       └── <name>/
│           ├── latest.json              # ExtensionHead (points to active revision/gen)
│           └── rev-<R>.json             # ML-DSA-65 SignedExtension
├── manifests/
│   └── <ext_erofs_cid>.json             # GenerationManifest (deduplicated blob CIDs & sizes)
├── images/
│   └── <ext_erofs_cid>.erofs            # Deterministic composefs EROFS metadata image
└── blobs/
    └── 00..ff/<blake3_cid>              # Shared CAS blobs with base OS
```

#### `ExtensionStatement` & `SignedExtension`

Signed by the OS Release Publisher's ML-DSA-65 key with domain separator
`b"minos-os-extension-v2\0"`:

```json
{
  "statement": {
    "name": "nvidia",
    "revision": 12,
    "arch": "x86_64-linux",
    "isa_level": null,
    "info": {
      "version": "580.95",
      "summary": "NVIDIA graphics driver",
      "homepage": "https://www.nvidia.com",
      "license": "LicenseRef-unfreeRedistributable",
      "requires": []
    },
    "installed_size": 1200000000,
    "erofs_cid": "<64-hex BLAKE3 of ext.erofs>",
    "abi": {
      "kind": "generation",
      "os_generation": 43,
      "kernel_uname": "6.12.7-minos"
    },
    "exports": {
      "bin": [
        "/nix/store/...-nvidia-x11/bin/nvidia-smi"
      ],
      "systemd_units": [
        "/nix/store/...-nvidia-persistenced/lib/systemd/system/nvidia-persistenced.service"
      ],
      "udev_rules": [
        "/nix/store/...-nvidia-udev/lib/udev/rules.d/70-nvidia.rules"
      ],
      "kernel_modules": "/nix/store/...-nvidia-modules/lib/modules/6.12.7-minos",
      "firmware": "/nix/store/...-nvidia-firmware/lib/firmware",
      "opengl_driver": "/nix/store/...-nvidia-x11",
      "dbus_policies": [],
      "desktop_entries": [],
      "man": []
    },
    "timestamp": 1766670000
  },
  "signature": "<base64url ML-DSA-65 signature>",
  "signer_id": "<16-hex>"
}
```

#### ABI Compatibility Modes

Just like `systemd-sysext`'s `ID` / `VERSION_ID` / `SYSEXT_LEVEL` checks, every extension declares
one of two ABI modes:

| `abi.kind` | When to use | Admission rule at boot |
|---|---|---|
| `"generation"` | Extensions carrying kernel modules, OpenGL/Vulkan drivers, or PAM/NSS modules (`nvidia`, `zfs`, vendor kmods) | Mounted **only** when `os_generation == booting_generation` (and `kernel_uname` matches). On mismatch or rollback, skipped cleanly with a journal warning. |
| `"userspace"` | Pure-userspace tools and self-contained daemons (`tailscale`, `printing`, `dev-tools`) | Mounted on any generation whose `minos_ext_abi` matches (e.g. `"26.05"`). |

### 4.3 Runtime Projection (Stage-2 Integration)

Mounting the extension's EROFS makes its `/nix/store/...` closure readable, and a small activation
step projects only the manifest's declared `exports` into ephemeral `/run` locations (never into
mutable `/` or `/nix/store`):

| Export field | Projected target | How the OS consumes it |
|---|---|---|
| `bin` | `/run/minos-ext/bin/<name>` | Appended to system `$PATH` (after `/run/current-system/sw/bin` so base OS wins) |
| `systemd_units` | `/run/systemd/system/<unit>` | Populated by a `systemd` generator (`/etc/systemd/system-generators/minos-ext-generator`) before systemd builds the initial boot transaction |
| `udev_rules` | `/run/udev/rules.d/<rule>` | Read natively by `systemd-udevd` |
| `dbus_policies` | `/run/dbus-1/system.d/<conf>` | Included by `dbus-broker` / `dbus` |
| `desktop_entries` | `/run/minos-ext/share/applications/` | Included in `XDG_DATA_DIRS` |
| `man` | `/run/minos-ext/share/man/<section>/` | `man` finds it next to `/run/minos-ext/bin` |
| `firmware` | `/run/minos-ext/firmware` | Registered via `firmware_class.path` or initrd firmware search path |
| `kernel_modules` | `/run/minos-ext/modules/<uname>` | Merged into module search path before `systemd-modules-load.service` |
| `opengl_driver` | `/run/opengl-driver-ext` (or merged into `/run/opengl-driver`) | Consumed by Mesa / EGL / Vulkan ICD loader |

All projection targets are verified at activation time to point strictly inside `/nix/store/` paths
belonging to the verified extension manifest (no path traversal, no symlinks into `/mnt/state` or
`/home`).

### 4.4 Enablement, Updates, Rollback & GC

- **Enabled list:** `/mnt/state/persist/current/etc/minos/extensions.json` (root-owned, checkpointed
  and rolled back with `persist/`):
  ```json
  {
    "schema": 1,
    "enabled": [
      { "name": "tailscale", "channel": "stable" },
      { "name": "nvidia", "channel": "stable" }
    ]
  }
  ```
- **CLI** (`minos ext`; changes ask for `sudo`). Extensions come from the repositories in
  [minos-command.md](./minos-command.md), section 2; `--repo <dir>` uses a folder instead.
  - `minos ext list` — list enabled extensions, and those the repositories have for this computer.
  - `minos ext info <name>` — show what an extension is, before enabling it.
  - `minos ext enable <name>` — fetch `SignedExtension` + `ext.erofs` + missing CAS blobs,
    verify ML-DSA-65 signature and `erofs_cid`, pin blobs, record in `extensions.json`. Takes
    effect on next reboot (reboot-only, matching the OS update model).
  - `minos ext disable <name>` — remove from `extensions.json` (unmounted on next reboot;
    blobs eligible for GC once unpinned).
  - `minos-ext status` — show mounted extensions, skipped extensions (e.g. ABI mismatch), and
    exported units/binaries.
- **Coordinated OS updates (`minos-updater pull`):** When staging OS generation `N+1`,
  `minos-updater` also fetches matching `generation`-locked extensions for `N+1` into CAS before
  staging the UKI, while keeping the `N` extension EROFS + blobs pinned until `N+1` is blessed.
- **Fail-open-to-base-OS on mismatch or corruption:** If an extension's EROFS is missing, fails
  signature/CID verification, or fails its ABI check in initrd, `uxp-boot` logs the error and boots
  the base OS without that extension (never stranding the machine). If an extension breaks boot
  (e.g. bad GPU driver), `minos-boot-guard` + boot counting rolls back to the previous blessed
  generation and its `persist/gen-<N>` checkpoint.
- **Garbage collection (`uxp-boot gc`):** Pins all blob CIDs referenced by:
  1. Blessed OS generation + candidate OS generation, and
  2. Enabled extensions matching either of those generations.

### 4.5 Security & SELinux Interaction

- **Trust boundary:** Extensions run with the same privilege as base OS packages (they can ship
  systemd units, udev rules, or kernel modules). That is why they **must** be signed by
  `publisher.pub` — local root cannot invent an unsigned extension.
- **SELinux:** `/nix/store` carries a single mount-option context (`store_t`) set by the initrd,
  so extension store paths inherit it automatically without per-file xattrs in EROFS. Note that
  this means SELinux policy cannot distinguish extension binaries from base-OS binaries in `store_t`;
  confined domains (`agent_t`, `app_t`) remain unable to control extension services or bypass their
  sandboxes.
- **Unwired hardware exports (pending):** `bin`, `systemd_units` (+ `enabled_units` →
  `multi-user.target.wants/`), `udev_rules`, and `desktop_entries` are active end-to-end;
  `firmware`, `kernel_modules`, and `opengl_driver` are projected under `/run/minos-ext/` but
  not yet wired into `firmware_class.path`, `modprobe`, or Mesa/Vulkan ICD search paths.
- **No base-OS shadowing:** Putting `os.erofs` ahead of extension EROFS images in `lowerdir` and
  `/run/current-system/sw/bin` ahead of `/run/minos-ext/bin` ensures extensions cannot silently
  replace core binaries.

### 4.6 Developer Extensions

Defined in `nixos/lib/dev-extensions.nix`; each is published and enabled on its own. They hold what
[mise](https://mise.jdx.dev) cannot install, or what needs device rules. Language runtimes and
single-binary tools stay with mise.

| Extension | Contents | Installed size (x86_64) |
|---|---|---|
| `dev-core` | GCC, make, autotools, pkg-config, headers of common libraries, gdb, valgrind, perf, rr, tcpdump, tshark, nmap | 1.3 GB |
| `dev-tracing` | bpftrace, which brings LLVM and Clang | 2.0 GB |
| `dev-containers` | Podman, Buildah, Skopeo, Distrobox, QEMU/KVM, virtiofsd | 1.9 GB |
| `dev-hardware` | adb, fastboot, OpenOCD, probe-rs, esptool, avrdude, dfu-util, flashrom, picocom, and udev rules | 468 MB |

```bash
nix build .#dev-core
./scripts/publish-extension.sh --name dev-core --revision 1 \
  --bundle result
```

- **Rootless containers** also need the base image (`minos.containers`, on by default on the
  desktop): `/etc/containers`, and 65536 subordinate IDs for every UID that systemd-homed can
  assign. The IDs lie in the range that homed maps unchanged into home directories.
- **Compiled programs** link to libraries in this extension, so they can stop working after an
  update. Build software for other machines in a container.
- **Man pages** are in the extension whose tools they describe, so they match the installed version.
  They add under 5 MB in all.
- **Packet capture, perf and bpftrace** need `sudo`: an extension cannot give a program capabilities.

### 4.7 Extension Metadata

| Field | Example | Checked |
|---|---|---|
| `arch` | `x86_64-linux`, `aarch64-linux` or `any` | `any` is for data only (documentation, firmware, fonts). It cannot export commands, units, kernel modules or graphics drivers, and publishing refuses it if a file is an x86 or 64-bit ARM program |
| `isa_level` (optional) | `x86-64-v3` | Against the CPU when enabling, and again in the initrd, because the disk can move to another computer. On an older CPU the extension is skipped and the reason logged, as for an ABI mismatch. ARM has no such agreed levels |
| `installed_size` | `1300000000` | Shown only. Enabling compares the files that are still missing with the free space |
| `info.requires` | `["containers"]` | Against `/etc/minos-features`, which lists the image's `minos.features`, when enabling. These are not other extensions: there is no dependency solver |
| `info.version`, `summary`, `homepage`, `license` | `Compilers and debuggers` | Shown only; `revision` decides what is newer |

**Several builds of one extension** keep one name and live side by side:
`extensions/x86_64-linux/<name>/`, `extensions/x86_64-linux-v3/<name>/` and `extensions/any/<name>/`.
`minos ext enable <name>` takes the newest revision that this computer can run and, among builds of
the same revision, the one for the highest CPU level.

**Signature.** It covers the whole statement as JSON, and a statement with an unknown field is
refused: a client that ignored a new requirement could mount something the machine cannot run. The
signature domain changed to `minos-os-extension-v2\0` with this format. No v1 extension was ever
published, so v1 is not supported.

---

## 5. Settled Decisions & Pre-Implementation Verification

### Settled decisions
- **Hostname, timezone & keymap:** First-boot auto-assigns a device-specific hostname (derived from
  hardware/device identity and persisted to `persist/current/etc/hostname`); timezone and keymap
  stay at defaults during first-boot onboarding and are configured later in COSMIC Settings.
- **Extensions lifecycle:** Strictly reboot-only (no hot-attach), treated as an exceptional escape
  hatch rather than everyday package management.
- **Extension signing:** Reuses the existing `publisher.pub` ML-DSA-65 key with domain separator
  `minos-os-extension-v2\0`.

### Pre-implementation verification item
- **`systemd-stub` `.extra.d` + boot-counting suffix:** Verify on the pinned `pkgs.systemd`
  whether `minos-gen<N>+3.efi` loads `minos-gen<N>.efi.extra.d/minos-local.addon.efi` (Section 3.4).

---

## 6. Order of Work

1. **Spec 1 — Persistent machine configuration**
   - Add `/etc/minos`, `/etc/udev/rules.d`, `/etc/sysctl.d` directory bind mounts in `uxp-boot`
     initrd.
   - Add `nixos/modules/machine-config.nix` (unmanaged `hostname`/`localtime`/`locale.conf`/`vconsole.conf`
     + boot restore + `systemd.paths` sync-back).
   - Add VM test verifying `hostnamectl` / `timedatectl` / `localectl` survive reboot and roll back
     with `persist/` checkpoints.
2. **Spec 2 — Signed `.addon.efi` (`minos-kargs`)**
   - Harden `crates/uxp-boot/src/cmdline.rs` to reject duplicate `minos.*` parameters.
   - Verify `systemd-stub` `.extra.d` behavior with boot-counted UKI filenames in the existing
     Secure Boot VM test (`nixos/tests/minos-update.nix`).
   - Implement `uxp-boot kargs` (`kargs.json`, denylist, `ukify` + `sbsign` with `db.key`, atomic
     ESP staging) and hook `minos-updater` to carry the addon onto newly staged UKIs.
   - Add VM test verifying allowed kargs take effect on normal boot, denied kargs are rejected,
     and `minos-rescue.efi` ignores local addons.
3. **Spec 3 — System extensions (`minos-ext`)**
   - Add `ExtensionStatement` / `SignedExtension` (`minos-os-extension-v2\0`) and multi-lowerdir
     `/nix/store` mount support to `uxp-boot`.
   - Add `scripts/publish-extension.sh` + Nix builder helper (`nixos/lib/extension-builder.nix`).
   - Add `minos-ext-generator` (systemd generator + `/run/minos-ext` projection) and `minos-ext` CLI,
     plus coordinated fetch/pin/GC in `minos-updater` and `uxp-boot gc`.
   - Add VM test verifying extension install, reboot activation, base-OS non-shadowing, ABI-mismatch
     skip on rollback, and signature rejection.
