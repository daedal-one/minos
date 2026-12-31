<p align="center">
  <img src="docs/minos-logo.svg" alt="MinOS logo" width="160" />
</p>

# MinOS

A COSMIC-based, UXP-native, AI-native Linux desktop distribution.

MinOS brings together:
- **COSMIC** (`cosmic-comp`, `cosmic-panel`, `pop-launcher`, `libcosmic`) — unmodified upstream desktop shell.
- **UXP** (Unified cross-device Protocol) — capability-scoped, cross-device resource fabric (`/uxp`, `uxp-portal`, `ipc/mcp`, `ipc/exec`).
- **ArtCraft (`storytold`)** — pure-Rust, Wayland-native creative & productivity apps (`PhotoCraft`, `VectorCraft`, `WordCraft`, `PdfCraft`) with native CLI and MCP control channels.

## Desktop Contents

Bare-metal images (and the HVF VM) ship:

- **Two sessions** at the greeter: **COSMIC** (preselected, it sorts first) and **MinOS AgentShell** (`minos.agentShell`).
- **ArtCraft apps:** PhotoCraft, VectorCraft, WordCraft and PdfCraft, built from the `daedal-one/*` `cosmic-minos` forks pinned in `flake.lock` (`minos.craftApps`; compiled at image build time).
- AgentShell starts the same per-user services as COSMIC (`/uxp` mount, portals, `minosd`), but no XDG autostart entries. Its `mpv` cannot play web URLs (no yt-dlp).
- **COSMIC Store** with Flatpak and Flathub (`minos.appStore`). Users in `wheel` install without a password prompt on their local session; others need an administrator. On bare metal, installed apps persist on the state partition and are not reverted by an OS rollback; in the VMs they are lost at shutdown.
- **Everyday command-line tools** (`minos.baseTools`): `git`, `jq`, `rsync`, `vim`, `file`, `tree`, `zip`/`unzip`, `htop`, `lsof`, `strace`, `killall`, `dig`, `lspci`, `lsusb`, and man pages. `git` is the minimal build, without `git send-email`, `gitk` and `git svn`.
- **More tools with mise** (`minos.devTools`): `mise use -g ripgrep node@24` installs tools and runtimes into your home, with no root and no reboot; a project's `mise.toml` selects its own versions. `nix-ld` lets ordinary Linux programs run.
- **Developer extensions** (`dev-core`, `dev-tracing`, `dev-containers`, `dev-hardware`): compilers and debuggers, rootless Podman and QEMU, and tools for phones and boards, for what mise cannot install. Enable each with `minos ext enable <name>`, then reboot. See `docs/machine-customization.md`, section 4.6.
- **One command for the system**: `minos` lists what it can do: status, updates, extensions, repositories, kernel arguments, disk. See `docs/minos-command.md`.
- **Firefox** with enterprise policies (`minos.browser`), default handler for web links. See [Browser policies](docs/system-architecture.md#8-browser-policies-and-applications).

MinOS has no Secret Service keyring (`minos.cosmic.pureRust`): Firefox is unaffected, but Flatpak apps that expect one store logins unprotected inside the encrypted home, or ask to sign in again.

## Patch-Minimization Policy

MinOS maintains **zero downstream patches** to COSMIC components and individual ArtCraft applications. All integration happens at clean architectural seams:
1. **Files & Assets:** `/uxp` FUSE mount + `uxp-portal` (`xdg-desktop-portal`).
2. **AI & Automation:** `uxp-mcp-bridge` wraps Craft MCP servers behind UXP capability tokens (`/uxp/dev/<host>/ipc/mcp`).
3. **Desktop UX:** Out-of-tree `libcosmic` binaries (`minos-launcher` and `cosmic-applet-uxp`).

## Zero-Setup Installation & Personal UXP Fabric Updates

Physical installation (`minos-tik`) follows **openSUSE Aeon's upstream `tik` zero-setup appliance flow**, adapted from Aeon's raw Btrfs/`kiwi` image deployment to MinOS's verified two-partition `uxp-boot` architecture:

**A TPM 2.0 and Secure Boot are required.** Put the firmware in Secure Boot Setup Mode first; the installer refuses to start otherwise.

- **Appliance USB Deploy (`minos-tik`):** Auto-launches on `tty1` with zero partitioning, timezone, user, or URL prompts—auto-detecting internal non-USB storage, asking for a single wipe confirmation, using **TPM 2.0 auto-seal + a 256-bit LUKS2 recovery key**, generating unique **on-device UEFI Secure Boot keys** (`PK`/`KEK`/`db`) inside encrypted `/mnt/state`, and locally PE-signing Generation 1 after verifying the dedicated `ML-DSA-65` OS Release Publisher signature.
- **First-Boot Graphical Onboarding & UXP Vault Escrow:** Boot #1 seals TPM 2.0 PCR 7 and opens native COSMIC onboarding (`minos-launcher --first-boot`) to provision an encrypted `systemd-homed` `.home` account, pair with your personal UXP fabric in one click, and automatically escrow the LUKS2 recovery key and Secure Boot fingerprints into `.vault/hardware/<device_id>.json`.
- **Personal UXP Fabric OTA Updates:** New generations (`./scripts/publish-update.sh --gen <N>`) distribute directly over your personal UXP fabric (`~/UXP-Shared/os` -> `/uxp/dev/<publisher>/fs/os`) with no external update URLs; devices verify the OS Release Publisher's `ML-DSA-65` signature (kept separate from the UXP Fabric Admin key), delta-fetch changed CAS blobs, reflink-checkpoint `/persist`, and locally PE-sign the staged UKI with their own `db.key`.
- **Compatibility:** Generation 26 (tag `baseline-1`, 2026-12-31) is the baseline. Later releases work with devices running the release before them and keep paired devices paired. If an update fails and the previous generation starts again, `uxp-agent restore-state` gives the agent back the state file it can read. Systems from before generation 25 have to be paired again after the update.

## Layout

```text
minos/
├── flake.nix                  # Pins nixpkgs, ArtCraft forks, UXP, NixOS profiles & crates
├── Cargo.toml                 # Rust workspace for MinOS native components
├── crates/
│   ├── uxp-boot/              # Verified initrd mount (@uxp-casd), EROFS/CAS builder, on-device SB & OTA
│   ├── uxp-mcp-bridge/        # Agent-agnostic, capability-gated MCP gateway over UXP
│   ├── uxp-clipd/             # UXP clipboard sync daemon
│   ├── cosmic-applet-uxp/     # Panel applet: fabric peers, AI leases & Profile-U shares
│   └── minos-launcher/        # Unified launcher, HUD, voice entrypoint & first-boot onboarding
├── nixos/
│   ├── modules/               # Declarative NixOS modules (COSMIC, UXP, Craft apps, bare-metal, updates)
│   └── profiles/              # Bare-metal, zero-setup USB installer (`minos-tik`), and VM profiles
├── scripts/                   # OS Publisher keygen, UXP fabric release publisher & USB ISO builder
└── docs/
    ├── system-architecture.md # Disk layout, XFS/OverlayFS/EROFS/FUSE stack, UKI boot, updates & threat model
    └── ux-architecture.md     # Unified launcher/HUD, voice-first model, and UXP trust UX
```

See [docs/system-architecture.md](docs/system-architecture.md) for the storage, boot, update, and security design, and [docs/ux-architecture.md](docs/ux-architecture.md) for the UX and AI bridge design.
