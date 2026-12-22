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

  sessionTarget = "minos-agentshell-session.target";
  systemctl = "${config.systemd.package}/bin/systemctl";

  # Kiosk child of cosmic-comp, so it starts once the Wayland socket exists: import the session
  # environment, then start the target that brings up graphical-session.target (/uxp, portals,
  # minosd). cosmic-comp exits when this does, so it lives as long as the compositor.
  sessionUnits = pkgs.writeShellScript "minos-agentshell-units" ''
    ${pkgs.dbus}/bin/dbus-update-activation-environment --systemd \
      WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_DESKTOP XDG_SESSION_TYPE
    ${systemctl} --user reset-failed
    ${systemctl} --user start --no-block ${sessionTarget}
    while kill -0 "$PPID" 2>/dev/null; do ${pkgs.coreutils}/bin/sleep 2; done
  '';

  compositor = pkgs.writeShellScript "minos-agentshell-compositor" ''
    exec ${pkgs.cosmic-comp}/bin/cosmic-comp "$@" ${sessionUnits}
  '';

  sessionLauncher = pkgs.writeShellScriptBin "minos-agentshell-launch" ''
    # Stop the units however the session ends, so that the next session starts them afresh.
    stop_units() {
      ${systemctl} --user stop ${sessionTarget}
      ${systemctl} --user unset-environment WAYLAND_DISPLAY XDG_SESSION_DESKTOP
    }
    trap stop_units EXIT
    trap 'kill "$!" 2>/dev/null; exit 143' HUP INT TERM

    ${lib.escapeShellArg "${cfg.sessionPackage}/bin/minos-agentshell-session"} \
      --cosmic-comp-bin ${compositor} \
      --http-port ${toString cfg.httpPort} \
      --browser ${lib.escapeShellArg browserBin} \
      --minosd-bin ${lib.escapeShellArg "${config.minos.daemon.package}/bin/minosd"} \
      --web-dir ${lib.escapeShellArg (toString cfg.webPackage)} \
      "$@" &
    wait $!
  '';

  desktopEntryText = ''
    [Desktop Entry]
    Name=MinOS AgentShell
    Comment=MinOS spatial Wayland session powered by cosmic-comp
    Exec=${sessionLauncher}/bin/minos-agentshell-launch
    Type=Application
    DesktopNames=COSMIC;MinOS-AgentShell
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
    enable = lib.mkEnableOption "MinOS AgentShell Wayland session powered by cosmic-comp";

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
    # Share the exact same per-user `minosd` daemon and `cosmic-comp` compositor as COSMIC.
    minos.daemon.enable = lib.mkDefault true;
    minos.daemon.httpListen = lib.mkDefault "127.0.0.1:${toString cfg.httpPort}";
    minos.daemon.staticDir = lib.mkDefault cfg.webPackage;

    # Enable UDisks2 for unprivileged USB/SD hotplug discovery and safe unmount (`udisksctl`).
    services.udisks2.enable = lib.mkDefault true;

    # Reuse `cosmic-comp` and `xdg-desktop-portal-cosmic` already in the COSMIC closure —
    # zero extra Wayland compositors (`labwc` / `cage` / `wlrctl` eliminated).
    xdg.portal.enable = lib.mkDefault true;
    xdg.portal.extraPortals = [ pkgs.xdg-desktop-portal-cosmic ];

    environment.systemPackages = [
      pkgs.cosmic-comp
      pkgs.udisks2
      # Without yt-dlp (and its Python stack); only the wrapper differs from pkgs.mpv.
      (pkgs.mpv.override { youtubeSupport = false; })
      # Not the browser: it only hosts the shell UI (the launcher uses its store path), so it
      # stays out of the application menus.
      cfg.sessionPackage
      sessionLauncher
      pkgs.wl-clipboard
    ];

    # Counterpart of cosmic-session.target. It deliberately does not want
    # xdg-desktop-autostart.target: XDG autostarts here are written for the COSMIC desktop.
    systemd.user.targets.minos-agentshell-session = {
      description = "MinOS AgentShell session";
      bindsTo = [ "graphical-session.target" ];
      before = [ "graphical-session.target" ];
      wants = [ "graphical-session-pre.target" ];
      after = [ "graphical-session-pre.target" ];
    };

    # Register `minos-agentshell.desktop` so `cosmic-greeter` offers both `COSMIC` and
    # `MinOS AgentShell` side-by-side at login while sharing `cosmic-comp` and `~/.config/cosmic`.
    services.displayManager.sessionPackages = [
      waylandSessionPkg
    ];

    # Explicit loopback alias for the trusted host origin; Chromium and systemd-resolved
    # also natively resolve `*.views.localhost` to `127.0.0.1` per RFC 6761.
    networking.hosts."127.0.0.1" = [ "minos.localhost" ];
  };
}
