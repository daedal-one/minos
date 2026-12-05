{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.cosmic;
  system = pkgs.stdenv.hostPlatform.system;

  # Pure-Rust libcosmic desktop entries — zero Python, GTK, or Qt dependencies
  minosLauncherDesktop = pkgs.makeDesktopItem {
    name = "com.minos.Launcher";
    desktopName = "MinOS AI";
    comment = "Unified MinOS launcher, 3-step AI onboarding, and UXP action bar";
    exec = "${self.packages.${system}.minos-launcher}/bin/minos-launcher";
    icon = "system-search-symbolic";
    categories = [ "System" "Utility" ];
  };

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
in
{
  options.minos.cosmic = {
    enable = lib.mkEnableOption "MinOS COSMIC desktop profile";
    replaceLauncher = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Install pure-Rust libcosmic minos-launcher without patching cosmic-comp.";
    };
  };

  config = lib.mkIf cfg.enable {
    services.desktopManager.cosmic.enable = true;
    services.displayManager.cosmic-greeter.enable = true;

    # Auto-open MinOS AI (onboarding on first run) on COSMIC login
    environment.etc."xdg/autostart/com.minos.Launcher.desktop".text = ''
      [Desktop Entry]
      Type=Application
      Name=MinOS AI
      Exec=${self.packages.${system}.minos-launcher}/bin/minos-launcher
      OnlyShowIn=COSMIC;
      X-GNOME-Autostart-enabled=true
    '';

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
