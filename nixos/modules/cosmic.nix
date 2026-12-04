{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.cosmic;
  system = pkgs.stdenv.hostPlatform.system;

  uiPython = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);

  mkMinosUi =
    { name, script, extraPath }:
    pkgs.stdenvNoCC.mkDerivation {
      pname = name;
      version = "0.1.0";
      dontUnpack = true;
      nativeBuildInputs = [
        pkgs.wrapGAppsHook4
        pkgs.gobject-introspection
      ];
      buildInputs = [
        pkgs.gtk4
        pkgs.libadwaita
        pkgs.gsettings-desktop-schemas
        uiPython
      ];
      installPhase = ''
        mkdir -p $out/bin
        printf '#!%s\n' "${uiPython}/bin/python3" > $out/bin/${name}
        tail -n +2 ${script} >> $out/bin/${name}
        chmod +x $out/bin/${name}
      '';
      preFixup = ''
        gappsWrapperArgs+=(--prefix PATH : "${lib.makeBinPath extraPath}")
      '';
    };

  minosOmnibar = mkMinosUi {
    name = "minos-omnibar";
    script = "${self}/ui/minos-omnibar.py";
    extraPath = [
      self.packages.${system}.minos-launcher
      self.packages.${system}.uxp-mcp-bridge
    ];
  };

  minosUxpTrust = mkMinosUi {
    name = "minos-uxp-trust";
    script = "${self}/ui/minos-uxp-tray.py";
    extraPath = [
      self.packages.${system}.uxp-mcp-bridge
    ];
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
