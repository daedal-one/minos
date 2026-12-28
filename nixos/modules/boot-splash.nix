# MinOS Graphical Boot Splash (Plymouth + UEFI BGRT framebuffer reuse + Daedal animated rings)
#
# - Reuses the UEFI GOP framebuffer (via Linux simpledrm + Plymouth `two-step`
#   with `UseFirmwareBackground=true`) for flicker-free boot.
# - Displays the animated concentric Daedal signal rings and MinOS watermark.
# - Pressing `Esc` toggles the live boot console (`details` mode, Plymouth default).
# - Integrates cleanly with systemd-initrd LUKS2 passphrase prompts.
# - Hands the screen to the compositor without a gap. A frame disappears when the process that
#   drew it exits, so Plymouth has to outlive the switch:
#     1. greetd prepares VT1 while Plymouth still owns the display (the console cannot draw);
#     2. greetd's PAM session runs `handoff`: Plymouth stops drawing, but its frame stays up;
#     3. the compositor's first frame replaces it;
#     4. `plymouth-quit` sees that and ends Plymouth.
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.bootSplash;
  daedalTheme = import ../lib/daedal-plymouth-theme.nix {
    inherit pkgs;
    logoSvg = ../../docs/minos-logo.svg;
  };
  plymouth = "${config.boot.plymouth.package}/bin/plymouth";

  # Runs as root in the PAM session of every login; does nothing once Plymouth is gone.
  handoff = pkgs.writeShellScript "minos-splash-handoff" ''
    ${plymouth} --ping 2>/dev/null || exit 0
    ${pkgs.coreutils}/bin/timeout 5 ${plymouth} deactivate
    exit 0
  '';

  # The splash can be up on the firmware's framebuffer (simpledrm) long before the GPU driver,
  # which udev loads. A compositor started in between would lose its display when the driver
  # takes over. The card's existence is not enough: logind refuses to open it ("No such
  # device") until udev has tagged it.
  waitForGpu = pkgs.writeShellScript "minos-wait-for-gpu" ''
    [[ " $(< /proc/cmdline) " != *" nomodeset "* ]] || exit 0
    # Sets `card` to a GPU that logind can open.
    find_gpu() {
      local driver
      for driver in /sys/class/drm/card*/device/driver; do
        [ -e "$driver" ] || continue
        [[ $(${pkgs.coreutils}/bin/readlink "$driver") != */simple-framebuffer ]] || continue
        card=''${driver%/device/driver}
        ${pkgs.gnugrep}/bin/grep -qsx 'G:master-of-seat' "/run/udev/data/c$(< "$card/dev")" && return
      done
      return 1
    }
    for ((i = 0; ; i++)); do
      ! find_gpu || break
      # 10 s, or up to 30 s while udev is still at work.
      if ((i >= 300)) || { ((i >= 100)) && [ ! -e /run/udev/queue ]; }; then
        echo "no GPU driver after $((i / 10)) s; starting on the firmware framebuffer"
        exit 0
      fi
      ${pkgs.coreutils}/bin/sleep 0.1
    done
    # Let Plymouth draw on it before the handoff tells it to stop.
    for ((i = 0; i < 20; i++)); do
      ${plymouth} --ping 2>/dev/null || exit 0
      ! ${pkgs.gnugrep}/bin/grep -qs 'allocated by = plymouthd' "/sys/kernel/debug/dri/''${card##*/card}/state" || exit 0
      ${pkgs.coreutils}/bin/sleep 0.1
    done
  '';

  quitAfterHandoff = pkgs.writeShellScript "minos-splash-quit" ''
    # Whether a display still shows a frame of Plymouth's.
    showing() {
      ${pkgs.gnugrep}/bin/grep -qs 'allocated by = plymouthd' /sys/kernel/debug/dri/*/state
    }
    gone=0
    for ((i = 0; i < 600; i++)); do
      ${plymouth} --ping 2>/dev/null || exit 0
      case $(${config.systemd.package}/bin/systemctl show -P ActiveState greetd.service) in
        active | activating | reloading) ;;
        # Nothing will take over: give the console back.
        *) exec ${plymouth} quit ;;
      esac
      if showing; then gone=0; else gone=$((gone + 1)); fi
      ((gone < 3)) || break
      ${pkgs.coreutils}/bin/sleep 0.1
    done
    ((gone >= 3)) || echo "no compositor took over the display within 60 s"
    exec ${plymouth} quit --retain-splash
  '';
in
{
  options.minos.bootSplash = {
    handoffPamRule = lib.mkOption {
      type = lib.types.str;
      internal = true;
      readOnly = true;
      default = lib.optionalString cfg.enable "session optional ${config.security.pam.package}/lib/security/pam_exec.so quiet ${handoff}";
      description = "First session rule of greetd's PAM service: frees the display for the compositor.";
    };
    enable = lib.mkEnableOption "MinOS graphical boot splash (Plymouth with animated Daedal rings and UEFI framebuffer reuse)";
  };

  config = lib.mkIf cfg.enable {
    boot.plymouth = {
      enable = true;
      # As the module's default, plus fixes for two crashes: while the machine is busy, and on quit.
      package = (pkgs.plymouth.override {
        systemd = config.boot.initrd.systemd.package;
      }).overrideAttrs (old: {
        patches = old.patches ++ [
          ../patches/plymouth-animation-delay.patch
          ../patches/plymouth-retain-splash-crash.patch
        ];
      });
      theme = daedalTheme.themeName;
      themePackages = [ daedalTheme.themePackage ];
      logo = daedalTheme.logoPng;
      showDelay = 0;
      # Draw on the firmware's framebuffer. By default Plymouth waits for the GPU driver, which
      # loads just before the greeter.
      extraConfig = "UseSimpledrm=1";
    };

    # Plymouth started in the initrd keeps reading its images from the initrd's copy of the theme.
    # Without that path in the booted system it has nothing to draw once the GPU driver replaces
    # the firmware's framebuffer.
    environment.etc."plymouth/initrd-themes".source =
      config.boot.initrd.systemd.contents."/etc/plymouth/themes".source;

    # Silent boot so the UEFI framebuffer stays clean until Plymouth takes over;
    # pressing Esc switches Plymouth to the live console details view.
    boot.consoleLogLevel = lib.mkDefault 3;
    boot.kernelParams = [
      "quiet"
      "splash"
      "rd.systemd.show_status=auto"
      "systemd.show_status=auto"
      "rd.udev.log_level=3"
      "udev.log_level=3"
      "vt.global_cursor_default=0"
    ];

    systemd.services = lib.mkIf config.services.greetd.enable {
      plymouth-quit = {
        after = [ "greetd.service" ];
        serviceConfig = {
          ExecStart = [
            ""
            "-${quitAfterHandoff}"
          ];
          TimeoutSec = lib.mkForce 90;
        };
      };
      greetd.serviceConfig = {
        ExecStartPre = lib.mkBefore [ "-${waitForGpu}" ];
        # "idle" would hold the greeter back up to 5 s, as plymouth-quit is waiting for it.
        Type = lib.mkForce "simple";
      };
    };
    # Bare metal replaces the whole PAM service and adds `handoffPamRule` itself.
    security.pam.services.greetd = lib.mkIf config.services.greetd.enable {
      rules.session.minos-splash = {
        order = 1000;
        control = "optional";
        modulePath = "${config.security.pam.package}/lib/security/pam_exec.so";
        args = [ "quiet" "${handoff}" ];
      };
    };
    # Plymouth ends after greetd starts, not before.
    services.greetd.greeterManagesPlymouth = true;
  };
}
