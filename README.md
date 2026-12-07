<p align="center">
  <img src="docs/minos-logo.svg" alt="MinOS logo" width="160" />
</p>

# MinOS

A COSMIC-based, UXP-native, AI-native Linux desktop distribution.

MinOS brings together:
- **COSMIC** (`cosmic-comp`, `cosmic-panel`, `pop-launcher`, `libcosmic`) — unmodified upstream desktop shell.
- **UXP** (Unified cross-device Protocol) — capability-scoped, cross-device resource fabric (`/uxp`, `uxp-portal`, `ipc/mcp`, `ipc/exec`).
- **ArtCraft (`storytold`)** — pure-Rust, Wayland-native creative & productivity apps (`PhotoCraft`, `VectorCraft`, `WordCraft`, `PdfCraft`) with native CLI and MCP control channels.

## Patch-Minimization Policy

MinOS maintains **zero downstream patches** to COSMIC components and individual ArtCraft applications. All integration happens at clean architectural seams:
1. **Files & Assets:** `/uxp` FUSE mount + `uxp-portal` (`xdg-desktop-portal`).
2. **AI & Automation:** `uxp-mcp-bridge` wraps Craft MCP servers behind UXP capability tokens (`/uxp/dev/<host>/ipc/mcp`).
3. **Desktop UX:** Out-of-tree `libcosmic` binaries (`minos-launcher` and `cosmic-applet-uxp`).

## Layout

```text
minos/
├── flake.nix                  # Pins nixpkgs, upstream storytold/* flakes, NixOS modules & crates
├── Cargo.toml                 # Rust workspace for MinOS native components
├── crates/
│   ├── uxp-mcp-bridge/        # Agent-agnostic, capability-gated MCP gateway over UXP
│   ├── cosmic-applet-uxp/     # Panel applet: fabric peers, active AI leases, revoke, Profile-U
│   └── minos-launcher/        # Unified launcher + HUD + voice entrypoint (libcosmic)
├── nixos/
│   └── modules/               # Declarative NixOS modules (COSMIC, UXP, Craft apps, MinOS UX)
└── docs/
    ├── system-architecture.md # Disk layout, XFS/OverlayFS/EROFS/FUSE stack, UKI boot, updates & threat model
    └── ux-architecture.md     # Unified launcher/HUD, voice-first model, and UXP trust UX
```

See [docs/system-architecture.md](docs/system-architecture.md) for the storage, boot, update, and security design, and [docs/ux-architecture.md](docs/ux-architecture.md) for the UX and AI bridge design.
