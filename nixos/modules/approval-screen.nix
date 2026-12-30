# Graphical consent dialog (`uxp-consent-dialog`, shared across COSMIC and AgentShell) plus the
# out-of-band `Ctrl+Alt+Shift+Esc` Fleet Diagnostic & Recovery Console on VT12 (`uxp-approve-screen`).
# See docs/key-protection.md, section 4.
{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.approvalScreen;
  sandbox = import ../lib/sandbox.nix;
  system = pkgs.stdenv.hostPlatform.system;
  bin = "${cfg.package}/bin/uxp-approve";
  dialogBin = "${cfg.package}/bin/uxp-consent-dialog";
  xkb = config.services.xserver.xkb;
  cage =
    if cfg.protections then
      pkgs.cage.override { wlroots_0_20 = pkgs.wlroots_0_20.override { enableXWayland = false; }; }
    else
      pkgs.cage;
  stateDir = "/var/lib/uxp-approve";
in
{
  options.minos.approvalScreen = {
    enable = lib.mkOption {
      type = lib.types.bool;
      default = config.minos.cosmic.enable || config.minos.agentShell.enable;
      defaultText = lib.literalExpression "config.minos.cosmic.enable || config.minos.agentShell.enable";
      description = "Enable the graphical UXP consent dialog (COSMIC & AgentShell) and Ctrl+Alt+Shift+Esc fleet diagnostic console.";
    };

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.uxp-approve;
      defaultText = lib.literalExpression "self.packages.<system>.uxp-approve";
      description = "Package providing `uxp-approve`, `uxp-consent-dialog`, and `uxp-approve-screen`.";
    };

    terminal = lib.mkOption {
      type = lib.types.ints.between 7 63;
      default = 12;
      description = "Virtual terminal used by the Ctrl+Alt+Shift+Esc Fleet Diagnostic & Recovery Console.";
    };

    protections = lib.mkOption {
      type = lib.types.bool;
      default = true;
      internal = true;
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = lib.versionAtLeast config.systemd.package.version "257";
        message = "minos.approvalScreen needs systemd 257 or later, whose logind announces Ctrl+Alt+Shift+Esc.";
      }
      {
        assertion =
          !lib.any (u: u.isNormalUser && lib.any (g: lib.elem g [ "input" "uinput" ]) u.extraGroups) (
            lib.attrValues config.users.users
          );
        message = "minos.approvalScreen: normal users must not be in `input` or `uinput`.";
      }
    ];

    services.udev.packages = lib.mkIf cfg.protections [
      (pkgs.writeTextDir "lib/udev/rules.d/72-minos-drm-card.rules" ''
        SUBSYSTEM=="drm", KERNEL=="card[0-9]*", GROUP="root", MODE="0600", TAG-="uaccess"
      '')
    ];

    users.groups.uxp-key = { };
    users.groups.uxp-approve = { };
    users.users.uxp-approve = {
      isSystemUser = true;
      group = "uxp-approve";
      home = stateDir;
    };
    security.pam.services.uxp-approve.startSession = true;
    # The user's password before a destructive action (crates/uxp-approve/src/auth.rs). Only the
    # password: a finger on the reader must not reboot the device.
    security.pam.services.uxp-approve-verify = {
      fprintAuth = false;
      u2fAuth = false;
    };

    # setgid: request.sock gets group `uxp-key`; session.sock (0666) checks caller UID via SO_PEERCRED;
    # ops.sock (0660 root:uxp-approve) serves strictly the VT12 fleet diagnostic console.
    systemd.tmpfiles.rules = [ "d /run/uxp-approve 2755 uxp-approve uxp-key -" ];

    systemd.services.uxp-approve-broker = {
      description = "MinOS consent broker and Ctrl+Alt+Shift+Esc SAK listener";
      wantedBy = [ "multi-user.target" ];
      after = [ "systemd-logind.service" "systemd-tmpfiles-setup.service" ];
      wants = [ "systemd-logind.service" ];
      serviceConfig = sandbox.strict // {
        User = "uxp-approve";
        ExecStart = "${bin} broker";
        Restart = "always";
        RestartSec = 1;
        StateDirectory = "uxp-approve";
        StateDirectoryMode = "0700";
        ReadWritePaths = [ "/run/uxp-approve" ];
        LimitCORE = 0;
        MemorySwapMax = 0;
      };
    };

    systemd.services.uxp-approve-ops = {
      description = "MinOS privileged telemetry & recovery broker for the VT12 Fleet Console";
      wantedBy = [ "multi-user.target" ];
      after = [ "systemd-logind.service" "systemd-tmpfiles-setup.service" "uxp-approve-broker.service" ];
      path = [
        config.systemd.package
        pkgs.iproute2
        pkgs.coreutils
        pkgs.util-linux
        "/run/current-system/sw"
      ];
      serviceConfig = {
        Type = "simple";
        User = "root";
        Group = "root";
        ExecStart = "${bin} ops-daemon --group uxp-approve";
        Restart = "always";
        RestartSec = 2;
        NoNewPrivileges = true;
        PrivateTmp = true;
        LimitCORE = 0;
        MemorySwapMax = 0;
      };
    };

    security.polkit.enable = true;
    security.polkit.extraConfig = ''
      polkit.addRule(function(action, subject) {
        if (action.id == "org.freedesktop.systemd1.manage-units" &&
            action.lookup("unit") == "uxp-approve-screen.service" &&
            action.lookup("verb") == "start" &&
            subject.user == "uxp-approve") {
          return polkit.Result.YES;
        }
      });
    '';

    systemd.services.uxp-approve-screen = {
      description = "MinOS Fleet Diagnostic & Recovery Console (Ctrl+Alt+Shift+Esc)";
      restartIfChanged = false;
      environment = {
        XDG_SESSION_TYPE = "wayland";
        WLR_RENDERER = "pixman";
        WLR_LIBINPUT_NO_DEVICES = "1";
        XKB_DEFAULT_LAYOUT = xkb.layout;
        XKB_DEFAULT_VARIANT = xkb.variant;
        XKB_DEFAULT_OPTIONS = xkb.options;
        XCURSOR_PATH = "/run/current-system/sw/share/icons";
        XCURSOR_THEME = "Pop";
      };
      # Close before the computer sleeps. Until then this screen holds the display and nothing else
      # can take over, so if it does not come back, neither does the computer. It also keeps the
      # details from being the first thing that whoever opens the lid sees.
      conflicts = [ "sleep.target" ];
      before = [ "sleep.target" ];
      unitConfig.StartLimitIntervalSec = 0;
      serviceConfig = sandbox.restrict // {
        User = "uxp-approve";
        PAMName = "uxp-approve";
        TTYPath = "/dev/tty${toString cfg.terminal}";
        TTYReset = true;
        TTYVHangup = true;
        TTYVTDisallocate = true;
        StandardInput = "tty-force";
        StandardOutput = "journal";
        StandardError = "journal";
        ExecStartPre =
          if cfg.protections then
            "+${bin} enter-terminal ${toString cfg.terminal}"
          else
            "+${pkgs.writeShellScript "enter-unprotected" ''
              ${pkgs.kbd}/bin/fgconsole > /run/uxp-approve-previous-vt
              ${pkgs.kbd}/bin/chvt ${toString cfg.terminal}
            ''}";
        ExecStart = "${cage}/bin/cage -- ${cfg.package}/bin/uxp-approve-screen";
        ExecStopPost = "+${bin} leave-terminal";
        RuntimeMaxSec = "15min";
        TimeoutStopSec = 5;
        ProtectSystem = "strict";
        InaccessiblePaths = [ "-/home" "-/root" "-/mnt" ];
        PrivateTmp = true;
        ProtectKernelTunables = true;
        ProtectKernelModules = true;
        ProtectKernelLogs = true;
        RestrictAddressFamilies = "AF_UNIX AF_NETLINK";
        LimitCORE = 0;
      };
    };

    # Shared GNOME-style graphical confirmation dialog watcher for both COSMIC and AgentShell.
    systemd.user.services.uxp-consent-agent = {
      description = "MinOS graphical UXP consent & pairing confirmation agent";
      wantedBy = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      unitConfig.ConditionUser = "!@system";
      environment = {
        UXP_CONSENT_DIALOG_BIN = dialogBin;
      };
      serviceConfig = {
        ExecStart = "${bin} consent-agent";
        Restart = "always";
        RestartSec = 2;
        NoNewPrivileges = true;
        PrivateTmp = true;
        LimitCORE = 0;
      };
    };

    systemd.services.minos-approval-state = lib.mkIf config.minos.bareMetal.enable {
      description = "Prepare the persistent approval broker state directory";
      unitConfig = {
        DefaultDependencies = false;
        RequiresMountsFor = "/mnt/state";
      };
      serviceConfig = sandbox.early // {
        Type = "oneshot";
        RemainAfterExit = true;
        ReadWritePaths = "/mnt/state";
        ExecStart = "${pkgs.coreutils}/bin/install -d -m 0700 /mnt/state/uxp-approve";
      };
    };
    fileSystems = lib.mkIf config.minos.bareMetal.enable {
      ${stateDir} = {
        device = "/mnt/state/uxp-approve";
        fsType = "none";
        options = [
          "bind"
          "nofail"
          "x-systemd.before=local-fs.target"
          "x-systemd.requires=minos-approval-state.service"
        ];
      };
    };
  };
}
