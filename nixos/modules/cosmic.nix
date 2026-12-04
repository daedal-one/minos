{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.cosmic;
  system = pkgs.stdenv.hostPlatform.system;

  uiPython = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);
  uiTypelibs = lib.makeSearchPath "lib/girepository-1.0" [
    pkgs.gtk4
    pkgs.libadwaita
    pkgs.pango.out
    pkgs.gdk-pixbuf
    pkgs.graphene
    pkgs.glib.out
  ];

  minosOmnibar = pkgs.writeShellApplication {
    name = "minos-omnibar";
    runtimeInputs = [
      uiPython
      self.packages.${system}.minos-launcher
      self.packages.${system}.uxp-mcp-bridge
    ];
    text = ''
      export GI_TYPELIB_PATH="${uiTypelibs}''${GI_TYPELIB_PATH:+:$GI_TYPELIB_PATH}"
      exec ${uiPython}/bin/python3 ${self}/ui/minos-omnibar.py "$@"
    '';
  };

  minosUxpTrust = pkgs.writeShellApplication {
    name = "minos-uxp-trust";
    runtimeInputs = [
      uiPython
      self.packages.${system}.uxp-mcp-bridge
    ];
    text = ''
      export GI_TYPELIB_PATH="${uiTypelibs}''${GI_TYPELIB_PATH:+:$GI_TYPELIB_PATH}"
      exec ${uiPython}/bin/python3 ${self}/ui/minos-uxp-tray.py "$@"
    '';
  };

  # Visible in COSMIC app library / launcher + auto-launched on first login for AI onboarding
  minosOmnibarDesktop = pkgs.makeDesktopItem {
    name = "com.minos.Omnibar";
    desktopName = "MinOS AI";
    comment = "Unified MinOS launcher, AI onboarding, and UXP action bar";
    exec = "${minosOmnibar}/bin/minos-omnibar";
    icon = "system-search-symbolic";
    categories = [ "System" "Utility" ];
  };

  minosUxpTrustDesktop = pkgs.makeDesktopItem {
    name = "com.minos.UxpTrust";
    desktopName = "MinOS UXP & AI Trust";
    comment = "UXP fabric peers, active AI leases, panic revoke, and Profile-U guest share";
    exec = "${minosUxpTrust}/bin/minos-uxp-trust";
    icon = "network-workgroup-symbolic";
    categories = [ "System" "Utility" ];
  };

  # Zero-patch COSMIC panel applet discovery via standard XDG desktop entry
  uxpAppletDesktop = pkgs.makeDesktopItem {
    name = "com.minos.CosmicAppletUxp";
    desktopName = "MinOS UXP Applet";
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
      description = "Install minos-launcher & MinOS AI omnibar without patching cosmic-comp.";
    };
  };

  config = lib.mkIf cfg.enable {
    services.desktopManager.cosmic.enable = true;
    services.displayManager.cosmic-greeter.enable = true;

    # Auto-open MinOS AI onboarding on first login if ~/.config/minos/agent.json does not exist yet
    environment.etc."xdg/autostart/com.minos.Omnibar.desktop".text = ''
      [Desktop Entry]
      Type=Application
      Name=MinOS AI Onboarding
      Exec=${minosOmnibar}/bin/minos-omnibar
      OnlyShowIn=COSMIC;
      X-GNOME-Autostart-enabled=true
    '';

    environment.systemPackages =
      with pkgs;
      [
        pop-launcher
        self.packages.${system}.cosmic-applet-uxp
        uxpAppletDesktop
        minosOmnibar
        minosOmnibarDesktop
        minosUxpTrust
        minosUxpTrustDesktop
      ]
      ++ lib.optionals cfg.replaceLauncher [
        self.packages.${system}.minos-launcher
      ];
  };
}
