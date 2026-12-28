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

  compositorFlags = lib.optionalString (
    !(config.services.desktopManager.cosmic.xwayland.enable or false)
  ) "--no-xwayland";

  # Docks native windows where the shell draws their frame, keeps them above the shell and ignores
  # the workspace swipe. Only for this session: COSMIC keeps the stock compositor.
  stageCompositor = pkgs.cosmic-comp.overrideAttrs (old: {
    patches = (old.patches or [ ]) ++ [ ../patches/cosmic-comp-agentshell-stage.patch ];
  });

  compositor = pkgs.writeShellScript "minos-agentshell-compositor" ''
    exec ${stageCompositor}/bin/cosmic-comp ${compositorFlags} "$@" ${sessionUnits}
  '';

  sessionLauncher = pkgs.writeShellScriptBin "minos-agentshell-launch" ''
    # Acquire the full login-shell environment (/etc/profile -> XDG_DATA_DIRS, PATH,
    # /run/wrappers/bin, fonts, cursors, XKB rules) just like upstream `start-cosmic`.
    if [ -n "''${SHELL:-}" ] && [ "''${1:-}" != "--in-login-shell" ]; then
      exec "$SHELL" -l -c "exec ${lib.escapeShellArg (placeholder "out")}/bin/minos-agentshell-launch --in-login-shell"
    fi
    if [ "''${1:-}" = "--in-login-shell" ]; then
      shift
    fi

    export PATH="/run/wrappers/bin:/run/current-system/sw/bin:${
      lib.makeBinPath [
        config.systemd.package
        pkgs.dbus
        pkgs.coreutils
      ]
    }''${PATH:+:$PATH}"
    export XDG_CURRENT_DESKTOP="COSMIC"
    export XDG_SESSION_DESKTOP="minos-agentshell"
    export XDG_SESSION_TYPE="wayland"
    export XCURSOR_THEME="''${XCURSOR_THEME:-Cosmic}"

    # Reset any failed graphical user units left over from a previous session.
    for unit in $(${systemctl} --user --no-legend --state=failed --plain list-units 2>/dev/null | ${pkgs.coreutils}/bin/cut -f1 -d' '); do
      partof="$(${systemctl} --user show -p PartOf --value "$unit" 2>/dev/null || true)"
      case "$partof" in
        cosmic-session.target|graphical-session.target|${sessionTarget})
          ${systemctl} --user reset-failed "$unit" 2>/dev/null || true
          ;;
      esac
    done

    if [ -z "''${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
      if [ -n "''${XDG_RUNTIME_DIR:-}" ] && [ -S "$XDG_RUNTIME_DIR/bus" ]; then
        export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
      else
        exec ${pkgs.dbus}/bin/dbus-run-session -- "$0" --in-login-shell "$@"
      fi
    fi

    # Stop the units however the session ends, so that the next session starts them afresh.
    stop_units() {
      ${systemctl} --user stop ${sessionTarget} 2>/dev/null || true
      ${systemctl} --user unset-environment WAYLAND_DISPLAY XDG_SESSION_DESKTOP 2>/dev/null || true
    }
    trap stop_units EXIT
    trap 'kill "$!" 2>/dev/null; exit 143' HUP INT TERM

    ${lib.optionalString config.minos.daemon.enable ''
      # Ensure systemd --user's shared minosd.service is started rather than racing a second copy.
      ${systemctl} --user start minosd.service 2>/dev/null || true
    ''}

    ${pkgs.systemd}/bin/systemd-cat -t minos-agentshell \
      ${lib.escapeShellArg "${cfg.sessionPackage}/bin/minos-agentshell-session"} \
        --cosmic-comp-bin ${compositor} \
        --http-port ${toString cfg.httpPort} \
        --browser ${lib.escapeShellArg browserBin} \
        --minosd-bin ${lib.escapeShellArg "${config.minos.daemon.package}/bin/minosd"} \
        --web-dir ${lib.escapeShellArg (toString cfg.webPackage)} \
        ${lib.optionalString config.minos.daemon.enable "--no-spawn-minosd"} \
        "$@" &
    wait $!
  '';

  desktopEntryText = ''
    [Desktop Entry]
    Name=MinOS AgentShell
    Comment=MinOS spatial Wayland session powered by cosmic-comp
    Exec=${sessionLauncher}/bin/minos-agentshell-launch
    Type=Application
    DesktopNames=COSMIC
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
