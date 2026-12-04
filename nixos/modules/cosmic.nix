{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.cosmic;
in
{
  options.minos.cosmic = {
    enable = lib.mkEnableOption "MinOS COSMIC desktop profile";
    replaceLauncher = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Bind Super to minos-launcher (unified launcher + HUD + voice) without patching cosmic-comp.";
    };
  };

  config = lib.mkIf cfg.enable {
    services.desktopManager.cosmic.enable = true;
    services.displayManager.cosmic-greeter.enable = true;

    # pop-launcher remains installed as the backend provider for apps/files/calc/windows
    environment.systemPackages = with pkgs; [
      pop-launcher
    ];
  };
}
