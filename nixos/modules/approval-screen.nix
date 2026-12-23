# The approval screen of docs/key-protection.md, section 4: a session of its own on its own
# terminal, where no program of the user can cover, read or drive it. Two protections keep the
# user's programs from taking it away: the terminal lock (`uxp-approve enter-terminal`) and the
# udev rule. Its compositor also leaves out X11. nixos/tests/approval-screen attacks all of it.
{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.approvalScreen;
  sandbox = import ../lib/sandbox.nix;
  system = pkgs.stdenv.hostPlatform.system;
  bin = "${cfg.package}/bin/uxp-approve";
  xkb = config.services.xserver.xkb;
  # With X11 support it listens on an abstract socket, which has no file permissions, so any program
  # can make it start an X server. That server refuses other users, but is better not there at all.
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
      default = config.minos.cosmic.enable;
      defaultText = lib.literalExpression "config.minos.cosmic.enable";
      description = "Whether to provide the approval screen, opened with Ctrl+Alt+Shift+Esc.";
    };

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.uxp-approve;
      defaultText = lib.literalExpression "self.packages.<system>.uxp-approve";
      description = "Package providing `uxp-approve` and `uxp-approve-screen`.";
    };

    terminal = lib.mkOption {
      type = lib.types.ints.between 7 63;
      default = 12;
      description = "Virtual terminal the screen is shown on. Nothing else may use it.";
    };

    # For the test, which shows that the attacks work without them.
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
        message = "minos.approvalScreen: a user in the groups `input` or `uinput` lets every program read the PIN or type into the approval screen.";
      }
    ];

    # The kernel gives the display to whoever opens the card while nobody has it, which is so for
    # an instant at each switch. Compositors get the card from logind, and programs draw through
    # the render node, so nobody else needs to open it.
    services.udev.packages = lib.mkIf cfg.protections [
      (pkgs.writeTextDir "lib/udev/rules.d/72-minos-drm-card.rules" ''
        SUBSYSTEM=="drm", KERNEL=="card[0-9]*", GROUP="root", MODE="0600", TAG-="uaccess"
      '')
    ];

    # Members may send requests. The key service will be the only one.
    users.groups.uxp-key = { };
    users.groups.uxp-approve = { };
    users.users.uxp-approve = {
      isSystemUser = true;
      group = "uxp-approve";
      home = stateDir;
    };
    security.pam.services.uxp-approve.startSession = true;

    # setgid: request.sock gets the group uxp-key.
    systemd.tmpfiles.rules = [ "d /run/uxp-approve 2755 uxp-approve uxp-key -" ];

    systemd.services.uxp-approve-broker = {
      description = "MinOS approval requests";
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
      description = "MinOS approval screen";
      restartIfChanged = false;
      environment = {
        XDG_SESSION_TYPE = "wayland";
        # No GPU driver code in the process that shows the PIN pad.
        WLR_RENDERER = "pixman";
        WLR_LIBINPUT_NO_DEVICES = "1";
        XKB_DEFAULT_LAYOUT = xkb.layout;
        XKB_DEFAULT_VARIANT = xkb.variant;
        XKB_DEFAULT_OPTIONS = xkb.options;
        XCURSOR_PATH = "/run/current-system/sw/share/icons";
        XCURSOR_THEME = "Pop";
      };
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
        # If this fails, the screen does not open and nothing can be approved.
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
        # Its devices come from logind, and its runtime directory is in /run/user, which
        # ProtectHome would hide.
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

    systemd.user.services.uxp-approve-notify = {
      description = "Tell the user that something is waiting for approval";
      wantedBy = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      unitConfig.ConditionUser = "!@system";
      serviceConfig = sandbox.user // {
        ExecStart = "${bin} notify";
        Restart = "on-failure";
        RestartSec = 5;
      };
    };

    # Bare metal has a tmpfs root. Outside persist/, so that no rollback brings back an old phrase.
    # nofail: without it the user is asked for a phrase again.
    systemd.services.minos-approval-state = lib.mkIf config.minos.bareMetal.enable {
      description = "Prepare the persistent approval screen state directory";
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
