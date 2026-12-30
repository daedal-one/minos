{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.uxp;
  system = pkgs.stdenv.hostPlatform.system;
  clipd = self.packages.${system}.uxp-clipd;
  sandbox = import ../lib/sandbox.nix;
  agentSystemUser = "uxp-agent";
  agentSystemUid = 891;

  # Commands a paired device runs after consent (`ipc/exec`) are children of uxp-agent and share its
  # sandbox. They work on the user's files, so $HOME stays writable except for credentials and the
  # places that start programs later. See docs/system-architecture.md, "Service sandboxing".
  agentHidden = [
    "%h/.ssh"
    "%h/.gnupg"
    "%h/.mozilla"
    "%h/.cache/mozilla"
    "%h/.config/mozilla"
    "%h/.config/chromium"
    "%h/.var/app"
    "%h/.local/share/flatpak"
    "%h/.local/share/minos-apps/org.mozilla.firefox"
    "%h/.local/share/keyrings"
    "%h/.config/minos"
    # The session bus, user manager, MCP bridge, HUD control tokens and portal FUSE mounts
    # would run commands or reach files outside the sandbox.
    "%t/bus"
    "%t/systemd"
    "%t/gnupg"
    "%t/keyring"
    "%t/gcr"
    "%t/minos-mcp"
    "%t/minos-apps"
    "%t/minos-hud"
    "%t/doc"
    # Podman's API socket, if the user turns it on, starts containers outside the sandbox.
    "%t/podman"
  ];
  agentReadOnly = [
    "%h/.bashrc"
    "%h/.bash_profile"
    "%h/.bash_login"
    "%h/.profile"
    "%h/.zshrc"
    "%h/.zshenv"
    "%h/.zprofile"
    "%h/.pam_environment"
    "%h/.config/autostart"
    "%h/.config/systemd"
    "%h/.config/environment.d"
    "%h/.config/fish"
    "%h/.config/cosmic"
    "%h/.local/bin"
    "%h/.local/share/applications"
    "%h/.local/share/dbus-1"
    "%h/.local/share/systemd"
    "%h/.local/state/nix"
    # Tools the user runs, and the record of which project configs they trust.
    "%h/.config/mise"
    "%h/.local/share/mise"
    "%h/.local/state/mise"
    "%h/.cache/mise"
    # Podman's settings can name programs to run, and its images hold what the user runs next.
    "%h/.config/containers"
    "%h/.local/share/containers"
  ];
  # A path that does not exist cannot be protected by systemd's `-` prefix, so pre-create
  # every hidden and read-only target a command could otherwise create after unit start.
  agentProtectPaths = pkgs.writeShellScript "uxp-agent-protect-paths" ''
    set -eu
    cd "$HOME"
    mkdir -p .mozilla .cache/mozilla .var/app \
      .config/autostart .config/systemd .config/environment.d .config/fish .config/cosmic \
      .config/mozilla .config/chromium .config/minos .local/bin .local/share/applications \
      .local/share/dbus-1 .local/share/systemd .local/share/flatpak \
      .local/share/minos-apps/org.mozilla.firefox .local/state/nix \
      .config/mise .local/share/mise .local/state/mise .cache/mise \
      .config/containers .local/share/containers
    mkdir -p -m 0700 .ssh .gnupg .local/share/keyrings
    if [ -n "''${XDG_RUNTIME_DIR:-}" ] && [ -d "$XDG_RUNTIME_DIR" ]; then
      mkdir -p -m 0700 \
        "$XDG_RUNTIME_DIR/gnupg" \
        "$XDG_RUNTIME_DIR/keyring" \
        "$XDG_RUNTIME_DIR/gcr" \
        "$XDG_RUNTIME_DIR/minos-mcp" \
        "$XDG_RUNTIME_DIR/minos-apps" \
        "$XDG_RUNTIME_DIR/minos-hud" \
        "$XDG_RUNTIME_DIR/doc" \
        "$XDG_RUNTIME_DIR/podman"
    fi
    # bash reads only the first of `.bash_profile`, `.bash_login`, `.profile`, so ensure
    # `.bash_profile` exists first before creating an empty `.bash_login` for read-only masking.
    if [ ! -e .bash_profile ] && [ ! -L .bash_profile ] && [ ! -e .bash_login ]; then
      echo '[ ! -r ~/.profile ] || . ~/.profile' > .bash_profile
    fi
    for f in .bashrc .bash_login .profile .zshrc .zshenv .zprofile .pam_environment; do
      [ -e "$f" ] || [ -L "$f" ] || : > "$f"
    done
  '';

  # Handed-off links open through the portal, outside uxp-agent's sandbox.
  openLink = pkgs.writeShellScriptBin "xdg-open" ''
    exec ${pkgs.systemd}/bin/busctl --user call org.freedesktop.portal.Desktop \
      /org/freedesktop/portal/desktop org.freedesktop.portal.OpenURI OpenURI 'ssa{sv}' "" "$1" 0
  '';
in
{
  options.minos.uxp = {
    enable = lib.mkEnableOption "MinOS UXP desktop fabric and MCP bridge services";
    mountPoint = lib.mkOption {
      type = lib.types.str;
      default = "/uxp";
      description = "POSIX mountpoint for uxp-fsd.";
    };
    mountOwner = lib.mkOption {
      type = lib.types.str;
      default = if config.users.users ? minos then "minos" else "root";
      description = "Owner of the UXP mountpoint; when \"root\", defaults to 0755 root:root and reassigns ownership to the provisioned primary MinOS homed user before greetd starts.";
    };

    fabric = {
      enable = lib.mkEnableOption "uxp-agent and live /uxp FUSE mount (uxp-fsd)";
      listenPort = lib.mkOption {
        type = lib.types.port;
        default = 7443;
        description = "UDP port for UXP QUIC transport (uxp/1, uxp-lite/1).";
      };
      agentPackage = lib.mkOption {
        type = lib.types.nullOr lib.types.package;
        default = null;
        description = "Package providing bin/uxp-agent (from UXP/uxp-fabric-node).";
      };
      fsdPackage = lib.mkOption {
        type = lib.types.nullOr lib.types.package;
        default = null;
        description = "Package providing bin/uxp-fsd built with --features fuse (from UXP/uxp-desktop).";
      };
      rdsPackage = lib.mkOption {
        type = lib.types.nullOr lib.types.package;
        default = null;
        description = "Package providing bin/uxp-rds for on-demand UXP-WAY Wayland screen sharing.";
      };
      guestGatewayPackage = lib.mkOption {
        type = lib.types.nullOr lib.types.package;
        default = self.packages.${system}.uxp-guest-gateway or null;
        description = "Package providing bin/uxp-guest-gateway for Profile-U guest shares.";
      };
    };

    voice = {
      enable = lib.mkEnableOption "PipeWire microphone capture + local whisper.cpp STT & piper TTS (models download on first use)";
    };

    clipboard = {
      enable = lib.mkEnableOption ''
        the UXP clipboard bridge (`ipc/clip`): syncs the COSMIC Wayland clipboard with a
        host peer (`uxp-clipd host` on macOS) and mirrors values under /uxp/dev/<peer>/ipc/clip
      '';
      hostAddress = lib.mkOption {
        type = lib.types.str;
        default = "10.0.2.2:7390";
        description = "Host peer address. QEMU user networking maps 10.0.2.2 to the host's loopback.";
      };
      tokenFwCfgName = lib.mkOption {
        type = lib.types.str;
        default = "opt/minos/uxp-clip-token";
        description = "QEMU fw_cfg blob carrying the shared session token (`-fw_cfg name=…,file=…`).";
      };
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [
    {
      # Per-session 64-hex-char tokens for ArtCraft live HUD control servers
      # (127.0.0.1:41701..41704) + $XDG_RUNTIME_DIR/minos-hud directory for Tier B libcosmic sockets.
      systemd.user.services.minos-hud-tokens = {
        description = "Generate per-session MinOS HUD control tokens for ArtCraft apps";
        wantedBy = [ "default.target" "graphical-session-pre.target" ];
        before = [ "graphical-session.target" "uxp-mcp-bridge.service" ];
        unitConfig.ConditionUser = "!@system";
        serviceConfig = sandbox.user // {
          Type = "oneshot";
          RemainAfterExit = true;
          ProtectHome = "read-only";
          # Writes $XDG_RUNTIME_DIR/minos-hud.
          ReadWritePaths = "%t";
          PrivateNetwork = true;
        };
        path = [ pkgs.coreutils pkgs.systemd pkgs.dbus ];
        script = ''
          dir="$XDG_RUNTIME_DIR/minos-hud"
          mkdir -p "$dir"
          chmod 0700 "$dir"
          for app in photocraft vectorcraft wordcraft pdfcraft; do
            tok="$dir/$app.token"
            if [ ! -s "$tok" ]; then
              umask 077
              od -An -tx1 -N32 /dev/urandom | tr -d ' \n' > "$tok"
              printf '\n' >> "$tok"
            fi
          done
          systemctl --user set-environment \
            PHOTOCRAFT_CONTROL_PORT=41701 \
            PHOTOCRAFT_CONTROL_TOKEN_FILE="$dir/photocraft.token" \
            VECTORCRAFT_CONTROL_PORT=41702 \
            VECTORCRAFT_CONTROL_TOKEN_FILE="$dir/vectorcraft.token" \
            WORDCRAFT_CONTROL_PORT=41703 \
            WORDCRAFT_CONTROL_TOKEN_FILE="$dir/wordcraft.token" \
            PDFCRAFT_CONTROL_PORT=41704 \
            PDFCRAFT_CONTROL_TOKEN_FILE="$dir/pdfcraft.token"
          dbus-update-activation-environment --systemd \
            PHOTOCRAFT_CONTROL_PORT PHOTOCRAFT_CONTROL_TOKEN_FILE \
            VECTORCRAFT_CONTROL_PORT VECTORCRAFT_CONTROL_TOKEN_FILE \
            WORDCRAFT_CONTROL_PORT WORDCRAFT_CONTROL_TOKEN_FILE \
            PDFCRAFT_CONTROL_PORT PDFCRAFT_CONTROL_TOKEN_FILE || true
        '';
      };

      # Wire uxp-mcp-bridge as a per-user systemd service exposing control + MCP sockets
      systemd.user.services.uxp-mcp-bridge = {
        description = "MinOS capability-gated UXP <-> MCP bridge";
        wantedBy = [ "graphical-session.target" ];
        partOf = [ "graphical-session.target" ];
        after = [ "minos-hud-tokens.service" ];
        unitConfig.ConditionUser = "!@system";
        path = [
          pkgs.libnotify
          "/run/current-system/sw" # cosmic-*, <app>-cli
        ];
        serviceConfig = {
          ExecStart = "${self.packages.${system}.uxp-mcp-bridge}/bin/uxp-mcp-bridge --daemon";
          Restart = "on-failure";
          RestartSec = 2;
        };
      };
    }

    (lib.mkIf cfg.clipboard.enable {
      boot.kernelModules = [ "qemu_fw_cfg" ];
      environment.systemPackages = [
        clipd
        pkgs.wl-clipboard
      ];

      # fw_cfg blobs are root-only (0400); hand the token to the session users' group
      # through tmpfs so the user service can read it. Absent blob = bridge stays idle.
      systemd.services.uxp-clip-token = {
        description = "Expose the UXP clipboard session token from QEMU fw_cfg";
        wantedBy = [ "multi-user.target" ];
        after = [ "systemd-modules-load.service" ];
        serviceConfig = sandbox.strict // {
          Type = "oneshot";
          RemainAfterExit = true;
          ReadWritePaths = "/run";
          # Hands the file to the users group.
          CapabilityBoundingSet = "CAP_CHOWN";
        };
        script = ''
          src=/sys/firmware/qemu_fw_cfg/by_name/${cfg.clipboard.tokenFwCfgName}/raw
          install -d -m 0750 -g users /run/minos
          if [ -r "$src" ]; then
            install -m 0440 -g users "$src" /run/minos/uxp-clip-token
          else
            echo "no fw_cfg token at $src; clipboard bridge disabled until one is provided"
          fi
        '';
      };

      systemd.user.services.uxp-clipd = {
        description = "UXP clipboard bridge (ipc/clip) to the host peer";
        wantedBy = [ "graphical-session.target" ];
        partOf = [ "graphical-session.target" ];
        after = [ "graphical-session.target" ];
        unitConfig = {
          ConditionPathExists = "/run/minos/uxp-clip-token";
          ConditionUser = "!@system";
        };
        path = [ pkgs.wl-clipboard ];
        serviceConfig = sandbox.user // {
          # Writes its mirror under the /uxp FUSE mount, which "strict" could leave read-only.
          ProtectSystem = "full";
          RestrictAddressFamilies = "AF_UNIX AF_INET AF_INET6";
          ExecStart = "${clipd}/bin/uxp-clipd guest --connect ${cfg.clipboard.hostAddress} --token-file /run/minos/uxp-clip-token --uxp-root ${cfg.mountPoint}";
          Restart = "always";
          RestartSec = 3;
        };
      };
    })

    (lib.mkIf cfg.fabric.enable {
      boot.kernelModules = [ "qemu_fw_cfg" ];
      networking.firewall.allowedUDPPorts = [ cfg.fabric.listenPort ];
      networking.firewall.allowedUDPPortRanges = [
        {
          from = 7444;
          to = 7465;
        }
      ];
      programs.fuse = {
        enable = true;
        userAllowOther = true;
      };

      users.groups.${agentSystemUser} = {
        gid = agentSystemUid;
      };
      users.users.${agentSystemUser} = {
        isSystemUser = true;
        uid = agentSystemUid;
        group = agentSystemUser;
        home = "/var/lib/uxp-agent";
      };
      minos.keyService.agentUid = lib.mkDefault agentSystemUid;

      systemd.tmpfiles.rules = [
        (if cfg.mountOwner == "root"
         then "d ${cfg.mountPoint} 0755 root root -"
         else "d ${cfg.mountPoint} 0755 ${cfg.mountOwner} users -")
        "d /run/uxp-agent 0711 ${agentSystemUser} ${agentSystemUser} -"
      ];

      systemd.services.minos-agent-state = lib.mkIf config.minos.bareMetal.enable {
        description = "Prepare the persistent UXP agent state directory";
        unitConfig = {
          DefaultDependencies = false;
          RequiresMountsFor = "/mnt/state";
        };
        serviceConfig = sandbox.early // {
          Type = "oneshot";
          RemainAfterExit = true;
          ReadWritePaths = "/mnt/state";
          ExecStart = "${pkgs.coreutils}/bin/install -d -m 0700 /mnt/state/uxp-agent";
        };
      };
      fileSystems = lib.mkIf config.minos.bareMetal.enable {
        "/var/lib/uxp-agent" = {
          device = "/mnt/state/uxp-agent";
          fsType = "none";
          options = [
            "bind"
            "nofail"
            "x-systemd.before=local-fs.target"
            "x-systemd.requires=minos-agent-state.service"
          ];
        };
      };

      systemd.services.minos-uxp-mountpoint = lib.mkIf (cfg.mountOwner == "root") {
        description = "Assign UXP FUSE mountpoint ownership to primary MinOS homed account";
        wantedBy = [ "multi-user.target" ];
        after = [ "systemd-tmpfiles-setup.service" "systemd-homed.service" ];
        before = [ "greetd.service" "display-manager.service" ];
        path = [ pkgs.coreutils pkgs.util-linux pkgs.gnugrep ];
        serviceConfig = sandbox.strict // {
          Type = "oneshot";
          RemainAfterExit = true;
          # Not ReadWritePaths: that would mount over ${cfg.mountPoint}, which the script takes to be in use.
          ProtectSystem = "full";
          CapabilityBoundingSet = "CAP_CHOWN CAP_FOWNER CAP_DAC_OVERRIDE";
        };
        script = ''
          SETUP_COMPLETE="/mnt/state/persist/current/var/lib/minos/setup-complete"
          if [ -r "$SETUP_COMPLETE" ]; then
            owner="$(head -n1 "$SETUP_COMPLETE" | tr -d '[:space:]')"
            if printf '%s' "$owner" | grep -Eq '^[a-z_][a-z0-9_-]{0,30}$'; then
              uid="$(id -u "$owner" 2>/dev/null || true)"
              if [ -n "$uid" ] && ! mountpoint -q ${lib.escapeShellArg cfg.mountPoint}; then
                install -d -m 0755 -o "$uid" -g 0 ${lib.escapeShellArg cfg.mountPoint}
              fi
            fi
          fi
        '';
      };

      # Allow uxp-agent's QUIC UDP sockets to allocate 8 MiB send/receive buffers without
      # silent kernel clamping to 208 KiB (which overflows during parallel bulk OTA bursts).
      boot.kernel.sysctl = {
        "net.core.rmem_max" = lib.mkDefault 8388608;
        "net.core.wmem_max" = lib.mkDefault 8388608;
      };

      environment.systemPackages =
        lib.optional (cfg.fabric.agentPackage != null) cfg.fabric.agentPackage
        ++ lib.optional (cfg.fabric.fsdPackage != null) cfg.fabric.fsdPackage
        ++ lib.optional (cfg.fabric.rdsPackage != null) cfg.fabric.rdsPackage
        ++ lib.optional (cfg.fabric.guestGatewayPackage != null) cfg.fabric.guestGatewayPackage;

      systemd.services.uxp-pairing-peers = {
        description = "Expose optional UXP pairing probe peers from QEMU fw_cfg";
        wantedBy = [ "multi-user.target" ];
        after = [ "systemd-modules-load.service" ];
        serviceConfig = sandbox.strict // {
          Type = "oneshot";
          RemainAfterExit = true;
          ReadWritePaths = "/run";
        };
        script = ''
          src=/sys/firmware/qemu_fw_cfg/by_name/opt/minos/uxp-pairing-peers/raw
          install -d -m 0755 /run/minos
          if [ -r "$src" ]; then
            install -m 0444 "$src" /run/minos/uxp-pairing-peers
          fi
        '';
      };

      systemd.user.services.minos-firstboot-seed-import = {
        description = "Import paired first-boot UXP fabric identity into encrypted systemd-homed profile";
        wantedBy = [ "default.target" "graphical-session-pre.target" ];
        before = [
          "uxp-key-login.service"
          "uxp-agent.service"
          "uxp-fsd.service"
          "uxp-mcp-bridge.service"
          "graphical-session.target"
        ];
        unitConfig.ConditionUser = "!@system";
        path = [ pkgs.coreutils ]
          ++ lib.optional config.minos.keyService.enable config.minos.keyService.package;
        serviceConfig = sandbox.user // {
          Type = "oneshot";
          RemainAfterExit = true;
          PrivateNetwork = true;
          ReadWritePaths = [ "%h" "-/mnt/state/persist/current/var/lib/minos" ]
            ++ lib.optional config.minos.keyService.enable "-/run/uxp-key";
        };
        script = ''
          exec ${pkgs.runtimeShell} ${../lib/firstboot-seed-import.sh} \
            ${if config.minos.keyService.enable then "keyd" else "plain"} \
            "/mnt/state/persist/current/var/lib/minos/firstboot-uxp-seed/$USER"
        '';
      };

      # A first-boot identity that could not be adopted yet: a login now would make another device
      # key, and the paired one would then be refused for good.
      systemd.user.services.uxp-key-login = lib.mkIf config.minos.keyService.enable {
        unitConfig.ConditionPathExists =
          "!/mnt/state/persist/current/var/lib/minos/firstboot-uxp-seed/%u/agent-state.json";
      };

      systemd.user.services.minos-firstboot-state-adopt = lib.mkIf (config.minos.keyService.enable && cfg.fabric.agentPackage != null) {
        description = "Hand seedless paired first-boot UXP membership state to uxp-agent";
        wantedBy = [ "default.target" ];
        after = [ "minos-firstboot-seed-import.service" "uxp-key-login.service" "uxp-agent.service" ];
        wants = [ "uxp-agent.service" ];
        unitConfig = {
          ConditionUser = "!@system";
          ConditionPathExists = "%h/.config/uxp/firstboot-adopt.json";
        };
        path = [ pkgs.coreutils cfg.fabric.agentPackage ];
        serviceConfig = sandbox.user // {
          Type = "oneshot";
          RemainAfterExit = true;
          PrivateNetwork = true;
          ReadWritePaths = [ "%h" "%t" "-/run/uxp-agent" ];
        };
        script = ''
          ADOPT_FILE="$HOME/.config/uxp/firstboot-adopt.json"
          if [ ! -f "$ADOPT_FILE" ] || [ -L "$ADOPT_FILE" ]; then
            exit 0
          fi
          for _ in $(seq 1 50); do
            if [ -S "$XDG_RUNTIME_DIR/uxp-agent.sock" ]; then
              break
            fi
            sleep 0.2
          done
          if uxp-agent --socket "$XDG_RUNTIME_DIR/uxp-agent.sock" adopt-firstboot "$ADOPT_FILE"; then
            rm -f "$ADOPT_FILE"
          fi
        '';
      };

      # The session bus through a proxy that only allows notifications, media players and opening
      # links: the bus itself would let uxp-agent, or a command it runs, start units outside the sandbox.
      systemd.user.services.uxp-agent-bus = lib.mkIf (cfg.fabric.agentPackage != null) {
        description = "Filtered session bus for uxp-agent";
        unitConfig.ConditionUser = "!@system";
        serviceConfig = sandbox.restrict // {
          ExecStart = "${pkgs.xdg-dbus-proxy}/bin/xdg-dbus-proxy unix:path=%t/bus %t/uxp-agent-bus --filter --talk=org.freedesktop.Notifications --talk=org.mpris.MediaPlayer2.* --call=org.freedesktop.portal.Desktop=org.freedesktop.portal.OpenURI.OpenURI@/org/freedesktop/portal/desktop";
          Restart = "always";
          RestartSec = 2;
        };
      };

      # System-isolated UXP fabric node daemon: runs as its own system user (`uxp-agent`, UID 891)
      # with ProtectHome=yes, delegating cryptographic operations to `uxp-keyd` when enabled so zero
      # private keys sit in the user's home directory or on disk.
      systemd.services."uxp-agent@" = lib.mkIf (cfg.fabric.agentPackage != null) {
        description = "UXP fabric node daemon for user %i";
        bindsTo = [ "user@%i.service" ];
        after = [ "user@%i.service" "uxp-pairing-peers.service" ]
          ++ lib.optional config.minos.keyService.enable "uxp-keyd.service";
        path = lib.optional config.services.tailscale.enable config.services.tailscale.package;
        unitConfig.StartLimitIntervalSec = 0;
        serviceConfig = sandbox.strict // {
          User = agentSystemUser;
          Group = agentSystemUser;
          ExecCondition = "${pkgs.coreutils}/bin/test %i -ge 1000 -a %i -le 60513";
          PrivateNetwork = false;
          IPAddressDeny = "";
          RestrictAddressFamilies = "AF_UNIX AF_INET AF_INET6 AF_NETLINK";
          RuntimeDirectory = "uxp-agent/%i";
          RuntimeDirectoryMode = "0711";
          StateDirectory = [ "uxp-agent" "uxp-agent/%i" ];
          StateDirectoryMode = "0700";
          UMask = "0077";
          ReadWritePaths = lib.optional config.minos.keyService.enable "-/run/uxp-key";
          MemorySwapMax = 0;
          LimitCORE = 0;
          Environment = [
            "UXP_PAIRING_PEERS_FILE=/run/minos/uxp-pairing-peers"
          ];
          # After a fallback to an earlier generation the state may be of a format that this agent
          # does not know. It then gets back the copy from before. "-": the agent reports the rest.
          ExecStartPre = "-${cfg.fabric.agentPackage}/bin/uxp-agent --config-dir /var/lib/uxp-agent/%i restore-state";
          ExecStart =
            "${cfg.fabric.agentPackage}/bin/uxp-agent run"
            + " --listen 0.0.0.0:${toString cfg.fabric.listenPort}"
            + " --socket /run/uxp-agent/%i/ctl.sock"
            + " --target-uid %i"
            + " --helper-listen /run/uxp-agent/%i/helper.sock"
            + " --config-dir /var/lib/uxp-agent/%i"
            + lib.optionalString config.minos.keyService.enable " --keyd-socket /run/uxp-key/key.sock --keyd-uid %i";
          Restart = "always";
          RestartSec = 2;
        };
      };

      systemd.services."user@" = lib.mkIf (cfg.fabric.agentPackage != null) {
        overrideStrategy = "asDropin";
        wants = [ "uxp-agent@%i.service" ];
      };

      # Zero-key user-session helper: bridges `%t/uxp-agent.sock`, Wayland clipboard, notifications,
      # link handoff, `~/UXP-Shared`, and sandboxed `ipc/exec` to `uxp-agent@%U.service`.
      systemd.user.services.uxp-agent = lib.mkIf (cfg.fabric.agentPackage != null) {
        description = "UXP user-session helper (zero-key bridge to uxp-agent)";
        wantedBy = [ "default.target" ];
        wants = [ "uxp-agent-bus.service" ];
        after = [ "minos-firstboot-seed-import.service" "uxp-agent-bus.service" ];
        before = [ "uxp-fsd.service" "uxp-mcp-bridge.service" ];
        unitConfig = {
          ConditionUser = "!@system";
          StartLimitIntervalSec = 0;
        };
        path = [
          pkgs.wl-clipboard
          pkgs.libnotify
          pkgs.pipewire # pw-cat, for shared audio
          pkgs.wireplumber # wpctl
          pkgs.playerctl
          openLink
        ];
        serviceConfig = sandbox.user // {
          # Exec'd commands must keep working: JITs, nested sandboxes and builds included.
          MemoryDenyWriteExecute = false;
          RestrictNamespaces = false;
          # These mount over parts of /proc, and the kernel then refuses a nested sandbox
          # (bubblewrap, Flatpak, the browser) its own /proc. They add nothing without privileges.
          ProtectHostname = false;
          ProtectKernelLogs = false;
          ProtectKernelTunables = false;
          SystemCallFilter = "~@clock @cpu-emulation @module @obsolete @raw-io @reboot @swap";
          SystemCallErrorNumber = "EPERM";
          RestrictAddressFamilies = "AF_UNIX AF_INET AF_INET6 AF_NETLINK";
          # %t holds its control socket; /run/uxp-agent holds the system daemon's ctl/helper sockets.
          # The mounted directories below $HOME cannot be renamed, which would otherwise move the
          # protected paths out of the way.
          ReadWritePaths = [ "%h" "%t" "-/run/uxp-agent" ];
          BindPaths = [
            "%h/.config"
            "%h/.local"
            "%h/.local/share"
            "%h/.local/share/minos-apps"
          ];
          InaccessiblePaths = map (p: "-${p}") agentHidden;
          ReadOnlyPaths = map (p: "-${p}") agentReadOnly;
          Environment = [
            "UXP_PAIRING_PEERS_FILE=/run/minos/uxp-pairing-peers"
            "DBUS_SESSION_BUS_ADDRESS=unix:path=%t/uxp-agent-bus"
          ];
          # Unsandboxed ("+"): it creates what the sandbox is then built around.
          ExecStartPre = "+${agentProtectPaths}";
          ExecStart = "${cfg.fabric.agentPackage}/bin/uxp-agent session-helper --socket %t/uxp-agent.sock --upstream /run/uxp-agent/%U/ctl.sock --helper-socket /run/uxp-agent/%U/helper.sock";
          Restart = "always";
          RestartSec = 2;
        };
      };

      # uxp-fsd is not sandboxed: it mounts /uxp for the whole session with the setuid fusermount3,
      # and every user-unit sandbox option implies NoNewPrivileges or a private mount namespace.
      systemd.user.services.uxp-fsd = lib.mkIf (cfg.fabric.fsdPackage != null) {
        description = "UXP FUSE namespace daemon mounting /uxp from uxp-agent";
        wantedBy = [ "graphical-session.target" ];
        after = [ "uxp-agent.service" ];
        requires = [ "uxp-agent.service" ];
        unitConfig.ConditionUser = "!@system";
        path = [ "/run/wrappers" pkgs.fuse3 ];
        environment.FUSERMOUNT_PATH = "/run/wrappers/bin/fusermount3";
        serviceConfig = {
          ExecStart = "${cfg.fabric.fsdPackage}/bin/uxp-fsd --mount ${cfg.mountPoint} --socket %t/uxp-agent.sock";
          Restart = "on-failure";
          RestartSec = 3;
        };
      };

      # On-demand UXP-WAY Remote Display publisher: sleeps idle (0% CPU, zero screenshots) unless a
      # consented peer currently has an active `wayland_display` stream open in `uxp-agent`.
      systemd.user.services.uxp-rds = lib.mkIf (cfg.fabric.rdsPackage != null) {
        description = "UXP-WAY on-demand Wayland screen capture bridge";
        wantedBy = [ "graphical-session.target" "minos-agentshell-session.target" ];
        partOf = [ "graphical-session.target" ];
        after = [ "uxp-agent.service" "graphical-session.target" ];
        unitConfig.ConditionUser = "!@system";
        path = [ pkgs.grim ];
        serviceConfig = sandbox.user // {
          PrivateNetwork = true;
          ProtectHome = "read-only";
          ReadWritePaths = [ "%t" ];
          ExecStart = "${cfg.fabric.rdsPackage}/bin/uxp-rds serve-screen 15";
          Restart = "on-failure";
          RestartSec = 3;
        };
      };
    })

    (lib.mkIf cfg.voice.enable {
      # Keep Python/PyTorch out of the pure-Rust OS closure: whisper-cpp is pure C/C++, and
      # voice.rs downloads standalone ONNX `piper` + compact voice weights on first use.
      environment.systemPackages = [
        pkgs.pipewire
        pkgs.whisper-cpp
      ] ++ lib.optional (pkgs ? piper-tts) pkgs.piper-tts;
    })
  ]);
}
