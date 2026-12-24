# MinOS Graphical Boot Splash (Plymouth + UEFI BGRT framebuffer reuse + Daedal animated rings)
#
# - Reuses the UEFI GOP framebuffer (via Linux simpledrm + Plymouth `two-step`
#   with `UseFirmwareBackground=true`) for flicker-free boot.
# - Displays the animated concentric Daedal signal rings and MinOS watermark.
# - Pressing `Esc` toggles the live boot console (`details` mode, Plymouth default).
# - Integrates cleanly with systemd-initrd LUKS2 passphrase prompts and hands off
#   DRM master cleanly to `greetd` / `cosmic-greeter`.
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.bootSplash;
  daedalTheme = import ../lib/daedal-plymouth-theme.nix {
    inherit pkgs;
    logoSvg = ../../docs/minos-logo.svg;
  };
in
{
  options.minos.bootSplash = {
    enable = lib.mkEnableOption "MinOS graphical boot splash (Plymouth with animated Daedal rings and UEFI framebuffer reuse)";
  };

  config = lib.mkIf cfg.enable {
    boot.plymouth = {
      enable = true;
      theme = daedalTheme.themeName;
      themePackages = [ daedalTheme.themePackage ];
      logo = daedalTheme.logoPng;
      showDelay = 0;
    };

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

    # Retain the final rendered Daedal splash frame in the DRM framebuffer when Plymouth
    # releases DRM master so `greetd` -> `cosmic-comp` transitions without flashing a text VT.
    systemd.services.plymouth-quit.serviceConfig.ExecStart = [
      ""
      "-${config.boot.plymouth.package}/bin/plymouth quit --retain-splash"
    ];

    # Ensure Plymouth releases DRM master (with splash pixels retained) before greetd launches cosmic-comp.
    systemd.services.greetd = lib.mkIf config.services.greetd.enable {
      after = [
        "plymouth-quit.service"
        "plymouth-quit-wait.service"
      ];
      wants = [
        "plymouth-quit.service"
        "plymouth-quit-wait.service"
      ];
    };
  };
}
