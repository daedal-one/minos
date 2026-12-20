{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.agentShell;
  system = pkgs.stdenv.hostPlatform.system;

  browserBin =
    if (cfg.browserPackage.meta.mainProgram or null) != null then
      lib.getExe cfg.browserPackage
    else
      "${cfg.browserPackage}/bin/chromium";

  sessionLauncher = pkgs.writeShellScriptBin "minos-agentshell-launch" ''
    exec ${lib.escapeShellArg "${cfg.sessionPackage}/bin/minos-agentshell-session"} \
      --compositor ${lib.escapeShellArg cfg.compositor} \
      --http-port ${toString cfg.httpPort} \
      --browser ${lib.escapeShellArg browserBin} \
      --cage-bin ${lib.escapeShellArg "${pkgs.cage}/bin/cage"} \
      --labwc-bin ${lib.escapeShellArg "${pkgs.labwc}/bin/labwc"} \
      --minosd-bin ${lib.escapeShellArg "${config.minos.daemon.package}/bin/minosd"} \
      --web-dir ${lib.escapeShellArg (toString cfg.webPackage)} \
      "$@"
  '';

  desktopEntryText = ''
    [Desktop Entry]
    Name=MinOS AgentShell
    Comment=MinOS AI-native Organic Focus Wayland session alongside COSMIC
    Exec=${sessionLauncher}/bin/minos-agentshell-launch
    Type=Application
    DesktopNames=MinOS-AgentShell
  '';

  waylandSessionPkg =
    pkgs.runCommand "minos-agentshell-wayland-session"
      {
        inherit desktopEntryText;
        passAsFile = [ "desktopEntryText" ];
        passthru.providedSessions = [ "minos-agentshell" ];
      }
      ''
        mkdir -p "$out/share/wayland-sessions"
        cp "$desktopEntryTextPath" "$out/share/wayland-sessions/minos-agentshell.desktop"
      '';
in
{
  options.minos.agentShell = {
    enable = lib.mkEnableOption "MinOS AgentShell Wayland session alongside COSMIC";

    compositor = lib.mkOption {
      type = lib.types.enum [
        "cage"
        "labwc"
      ];
      default = "labwc";
      description = ''
        Wayland compositor hosting AgentShell:
        - `"labwc"` (default): multi-window stacking/tiling escape-hatch compositor so native
          ArtCraft, COSMIC (`cosmic-term`, `cosmic-files`), and `xdg-open` windows can float or
          tile alongside AgentShell out of the box.
        - `"cage"`: pure single-surface zero-overhead Wayland kiosk compositor.
      '';
    };

    browserPackage = lib.mkOption {
      type = lib.types.package;
      default = pkgs.chromium;
      defaultText = lib.literalExpression "pkgs.chromium";
      description = "Ozone-Wayland Chromium-compatible browser package hosting the AgentShell UI and origin-isolated SEP-1865 `*.views.localhost` iframes.";
    };

    httpPort = lib.mkOption {
      type = lib.types.port;
      default = 4319;
      description = "Loopback TCP port for `minosd` HTTP/1.1, RFC 6455 WebSocket (`/ws`), and SEP-1865 `*.views.localhost:<port>` endpoints.";
    };

    webPackage = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.minos-agentshell-web;
      defaultText = lib.literalExpression "self.packages.<system>.minos-agentshell-web";
      description = "Static web bundle served by `minosd --static-dir` for AgentShell.";
    };

    sessionPackage = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.minos-agentshell-session;
      defaultText = lib.literalExpression "self.packages.<system>.minos-agentshell-session";
      description = "Package providing the pure-Rust `minos-agentshell-session` Wayland supervisor and `hw-status` probe.";
    };
  };

  config = lib.mkIf cfg.enable {
    # Share the exact same per-user `minosd` daemon across COSMIC and AgentShell.
    minos.daemon.enable = lib.mkDefault true;
    minos.daemon.httpListen = lib.mkDefault "127.0.0.1:${toString cfg.httpPort}";
    minos.daemon.staticDir = lib.mkDefault cfg.webPackage;

    # Enable UDisks2 for unprivileged USB/SD hotplug discovery and safe unmount (`udisksctl`).
    services.udisks2.enable = lib.mkDefault true;

    environment.systemPackages = [
      pkgs.cage
      pkgs.labwc
      pkgs.wlrctl
      pkgs.udisks2
      pkgs.mpv
      cfg.browserPackage
      cfg.sessionPackage
      sessionLauncher
      pkgs.wl-clipboard
    ];

    # Register `minos-agentshell.desktop` so `cosmic-greeter` offers both `COSMIC` and
    # `MinOS AgentShell` side-by-side at login without altering or patching `minos.cosmic`.
    services.displayManager.sessionPackages = [
      waylandSessionPkg
    ];

    # Explicit loopback alias for the trusted host origin; Chromium and systemd-resolved
    # also natively resolve `*.views.localhost` to `127.0.0.1` per RFC 6761.
    networking.hosts."127.0.0.1" = [ "minos.localhost" ];
  };
}
