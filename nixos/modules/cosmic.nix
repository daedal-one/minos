{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.cosmic;
  system = pkgs.stdenv.hostPlatform.system;

  # Zero-patch COSMIC panel applet discovery via standard XDG desktop entry
  uxpAppletDesktop = pkgs.makeDesktopItem {
    name = "com.minos.CosmicAppletUxp";
    desktopName = "MinOS UXP & AI Trust";
    comment = "UXP fabric peers, active AI leases, panic revoke, and Profile-U guest share";
    exec = "${self.packages.${system}.cosmic-applet-uxp}/bin/cosmic-applet-uxp";
    icon = "network-workgroup-symbolic";
    categories = [ "System" "Utility" ];
    extraConfig = {
      "X-CosmicApplet" = "true";
      "NoDisplay" = "true";
    };
  };

  minosLauncherDesktop = pkgs.makeDesktopItem {
    name = "com.minos.Launcher";
    desktopName = "MinOS Launcher";
    comment = "Unified launcher, AI action HUD, and voice entrypoint";
    exec = "${self.packages.${system}.minos-launcher}/bin/minos-launcher";
    icon = "system-search-symbolic";
    categories = [ "System" ];
    extraConfig = {
      "NoDisplay" = "true";
    };
  };
in
{
  options.minos.cosmic = {
    enable = lib.mkEnableOption "MinOS COSMIC desktop profile";
    replaceLauncher = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Install minos-launcher as the unified launcher + HUD + voice entrypoint without patching cosmic-comp.";
    };
  };

  config = lib.mkIf cfg.enable {
    services.desktopManager.cosmic.enable = true;
    services.displayManager.cosmic-greeter.enable = true;

    # pop-launcher remains installed as the backend provider for apps/files/calc/windows
    environment.systemPackages =
      with pkgs;
      [
        pop-launcher
        self.packages.${system}.cosmic-applet-uxp
        uxpAppletDesktop
      ]
      ++ lib.optionals cfg.replaceLauncher [
        self.packages.${system}.minos-launcher
        minosLauncherDesktop
      ];
  };
}
