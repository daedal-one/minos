{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.cosmic;
  system = pkgs.stdenv.hostPlatform.system;

  # Copy of a cached store path minus `paths` (relative to the output), with its
  # self-references rewritten to the copy. Same name, so it can stand in for the original
  # via system.replaceDependencies without rebuilding it or anything that depends on it.
  pruned =
    pkg: paths:
    pkgs.runCommand pkg.name { } ''
      cp -a ${pkg} $out
      chmod -R u+w $out
      ${lib.concatMapStringsSep "\n" (p: ''rm -rf "$out/${p}"'') paths}
      grep -rlF --null ${pkg} $out | xargs -0r sed -i "s|${pkg}|$out|g"
      find $out -type l | while read -r l; do
        t=$(readlink "$l")
        case "$t" in ${pkg}*) ln -sfn "$out''${t#${pkg}}" "$l" ;; esac
      done
    '';

  # COSMIC's system-wide shortcut actions with the Launcher action (Super) pointed at the
  # MinOS HUD instead of cosmic-launcher, plus an Alt+Space fallback for remote VNC/Screen
  # Sharing sessions where macOS intercepts Cmd/Super. User overrides in ~/.config/cosmic win.
  shortcutsDir = "share/cosmic/com.system76.CosmicSettings.Shortcuts/v1";
  minosSystemActions = pkgs.runCommand "minos-cosmic-system-actions" { } ''
    src=${pkgs.cosmic-settings-daemon}/${shortcutsDir}/system_actions
    defaults_src=${pkgs.cosmic-comp}/${shortcutsDir}/defaults
    mkdir -p $out/${shortcutsDir}
    grep -q 'Launcher: "cosmic-launcher"' $src
    sed 's|Launcher: "cosmic-launcher"|Launcher: "${self.packages.${system}.minos-launcher}/bin/minos-launcher"|' \
      $src > $out/${shortcutsDir}/system_actions
    grep -q '(modifiers: \[Super\]): System(Launcher),' $defaults_src
    sed 's|(modifiers: \[Super\]): System(Launcher),|(modifiers: [Super]): System(Launcher),\n    (modifiers: [Alt], key: "space"): System(Launcher),|' \
      $defaults_src > $out/${shortcutsDir}/defaults
  '';

  # COSMIC's first-run panel layouts with the UXP applet added: access requests from paired
  # devices are answered there, so it has to be on the panel without the user adding it.
  minosPanelLayouts = pkgs.runCommand "minos-cosmic-panel-layouts" { } ''
    cd ${pkgs.cosmic-initial-setup}/share/cosmic-layouts
    for f in */com.system76.CosmicPanel.Panel/v1/plugins_wings; do
      grep -q '"com.system76.CosmicAppletNotifications",' "$f"
      mkdir -p "$out/share/cosmic-layouts/$(dirname "$f")"
      sed 's|"com.system76.CosmicAppletNotifications",|"com.minos.CosmicAppletUxp",\n    &|' \
        "$f" > "$out/share/cosmic-layouts/$f"
    done
  '';

  # Pure-Rust libcosmic desktop entries — zero Python, GTK, or Qt dependencies
  minosLauncherDesktop = pkgs.makeDesktopItem {
    name = "com.minos.Launcher";
    desktopName = "MinOS AI";
    comment = "Unified MinOS launcher and UXP action bar";
    exec = "${self.packages.${system}.minos-launcher}/bin/minos-launcher";
    icon = "system-search-symbolic";
    categories = [ "System" "Utility" ];
  };

  minosSettingsDesktop = pkgs.makeDesktopItem {
    name = "com.minos.Settings";
    desktopName = "MinOS AI & UXP Settings";
    comment = "Configure AI provider, API key, trust defaults, and UXP device identity";
    exec = "${self.packages.${system}.minos-launcher}/bin/minos-launcher --settings";
    icon = "preferences-system-symbolic";
    categories = [ "Settings" "System" ];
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

  # Tier B HUD seam + shared Cargo target dir: build all 4 interactive COSMIC GUI apps
  # (cosmic-files, cosmic-edit, cosmic-term, cosmic-player) in a single derivation with a
  # shared CARGO_TARGET_DIR so libcosmic/iced/wgpu/naga/zbus/image compile ONCE instead of 4x,
  # while also stripping unused X11 features (MinOS is Wayland-only).
  cosmicHudBundle =
    let
      apps = [
        {
          name = "cosmic-files";
          pkg = pkgs.cosmic-files;
          packages = "cosmic-files cosmic-files-thumbnailer cosmic-files-applet";
        }
        {
          name = "cosmic-edit";
          pkg = pkgs.cosmic-edit;
          packages = "";
        }
        {
          name = "cosmic-term";
          pkg = pkgs.cosmic-term;
          packages = "";
        }
        {
          name = "cosmic-player";
          pkg = pkgs.cosmic-player;
          packages = "";
        }
      ];
      targetTriple = pkgs.stdenv.hostPlatform.rust.rustcTargetSpec;
    in
    pkgs.stdenv.mkDerivation {
      pname = "minos-cosmic-hud-bundle";
      version = pkgs.cosmic-files.version;
      dontUnpack = true;
      dontConfigure = true;
      dontUseJustBuild = true;
      dontUseJustInstall = true;
      dontUseJustCheck = true;
      doCheck = false;

      nativeBuildInputs = with pkgs; [
        rustc
        cargo
        just
        pkg-config
        python3
        rustPlatform.bindgenHook
        libcosmicAppHook
      ];

      buildInputs = lib.concatMap (a: a.pkg.buildInputs or [ ]) apps;

      env =
        {
          CARGO_NET_OFFLINE = "true";
          CARGO_BUILD_TARGET = targetTriple;
        }
        // lib.optionalAttrs pkgs.stdenv.hostPlatform.isAarch64 {
          CARGO_PROFILE_RELEASE_LTO = "false";
          CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "8";
        };

      buildPhase = ''
        runHook preBuild
        mkdir -p "$NIX_BUILD_TOP/shared-target" "$out"
        export CARGO_TARGET_DIR="$NIX_BUILD_TOP/shared-target"

        build_cosmic_app() {
          local name="$1" src="$2" vendor="$3" extra_pkgs="$4"
          local app_dir="$NIX_BUILD_TOP/work/$name"
          local vendor_dir="$NIX_BUILD_TOP/vendors/$name"
          echo "=== Building $name (shared CARGO_TARGET_DIR) ==="
          mkdir -p "$app_dir" "$vendor_dir"
          cp -a "$src/." "$app_dir/"
          chmod -R u+w "$app_dir"

          cp -a "$vendor/.cargo" "$vendor_dir/.cargo"
          chmod -R u+w "$vendor_dir/.cargo"
          for entry in "$vendor"/*; do
            local base
            base=$(basename "$entry")
            if ls "$entry"/libcosmic* >/dev/null 2>&1; then
              cp -a "$entry" "$vendor_dir/$base"
              chmod -R u+w "$vendor_dir/$base"
            else
              ln -s "$entry" "$vendor_dir/$base"
            fi
          done

          python3 ${../patches/apply-libcosmic-hud.py} "$vendor_dir" ${../patches/libcosmic_hud_bridge.rs}
          mkdir -p "$app_dir/.cargo"
          sed "s|@vendor@|$vendor_dir|g" "$vendor_dir/.cargo/config.toml" > "$app_dir/.cargo/config.toml"

          pushd "$app_dir" >/dev/null
          if [ -n "$extra_pkgs" ]; then
            for p in $extra_pkgs; do
              cargo build -j "$NIX_BUILD_CORES" --target "$CARGO_BUILD_TARGET" --offline --profile release --package "$p"
            done
          else
            cargo build -j "$NIX_BUILD_CORES" --target "$CARGO_BUILD_TARGET" --offline --profile release
          fi
          just --set prefix "$out" --set cargo-target-dir "$CARGO_TARGET_DIR/$CARGO_BUILD_TARGET" install
          popd >/dev/null
        }

        ${lib.concatMapStringsSep "\n" (a: ''
          build_cosmic_app "${a.name}" "${a.pkg.src}" "${a.pkg.cargoDeps}" "${a.packages}"
        '') apps}

        runHook postBuild
      '';

      installPhase = ''
        runHook preInstall
        # Binaries, desktop entries, and icons were installed per-app via `just install` above.
        runHook postInstall
      '';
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
    hudBridge = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Rebuild cosmic-files, cosmic-edit, cosmic-term, and cosmic-player with the libcosmic MinOS HUD menu bridge.";
    };
    pureRust = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Keep Qt, GTK and Python out of the COSMIC desktop. Web browsers are the exception:
        `minos.browser` (Firefox) and `minos.agentShell` (Chromium) bring GTK 3 with them, and
        Flatpak apps bring their own runtimes. `minos.agentShell` also brings Python (mpv's
        umpv script, udisks' xfsprogs). Turns off the upstream COSMIC
        defaults that pull those toolkits in: Qt theming (qt5ct/qt6ct), the GTK portal and
        nm-applet, gvfs (GNOME Online Accounts, samba), udisks (xfsprogs; kept when
        `minos.agentShell` is on, which needs it for removable media), Orca and
        speech-dispatcher, system76-scheduler (bcc), switcheroo-control, geoclue,
        gnome-keyring and the nixos-rebuild tools; stubs Orca in cosmic-greeter and drops
        gstreamer's Python doc script. Costs: no screen reader, no network/trash mounts in
        cosmic-files, no Secret Service keyring, and GTK/Qt apps are unthemed.
      '';
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [
  (lib.mkIf cfg.pureRust {
    environment.cosmic.excludePackages = with pkgs; [
      networkmanagerapplet
      orca
    ];
    qt.enable = lib.mkForce false;
    xdg.portal.extraPortals = lib.mkForce [ pkgs.xdg-desktop-portal-cosmic ];
    # gnome-keyring links GTK 3 (gcr prompts). Firefox has its own password store; Chromium and
    # Flatpak apps that want the Secret Service fall back to their own unprotected store.
    services.gnome.gnome-keyring.enable = lib.mkForce false;
    services.orca.enable = lib.mkForce false;
    services.speechd.enable = lib.mkForce false;
    services.gvfs.enable = lib.mkForce false;
    services.udisks2.enable = lib.mkForce config.minos.agentShell.enable;
    services.system76-scheduler.enable = lib.mkForce false;
    services.switcherooControl.enable = lib.mkForce false;
    # geoclue's demo agent links GTK 3; location is only used for night-light timing.
    services.geoclue2.enable = lib.mkForce false;
    # Runtime references options can't switch off: cosmic-greeter hard-codes Orca's path;
    # gstreamer, flatpak and mesa ship Python helper scripts; flatpak's icon-cache trigger
    # and geoclue's (disabled) daemon/demo reference GTK 3. Rewrite them in place
    # (same-length store names) instead of rebuilding everything that depends on them.
    system.replaceDependencies.replacements = [
      {
        oldDependency = pkgs.mesa.out;
        newDependency = pruned pkgs.mesa.out [
          "bin/mesa-overlay-control.py"
          "bin/mesa-screenshot-control.py"
        ];
      }
      {
        # The portal links libgeoclue only; the daemon is off (services.geoclue2).
        oldDependency = pkgs.geoclue2.out;
        newDependency = pruned pkgs.geoclue2.out [ "libexec" ];
      }
      {
        oldDependency = pkgs.orca;
        newDependency = pkgs.runCommand "orca-${pkgs.orca.version}" { } ''
          mkdir -p $out/bin
          printf '#!/bin/sh\n# Orca is not part of the pure-Rust MinOS image.\nexit 0\n' > $out/bin/orca
          chmod +x $out/bin/orca
        '';
      }
      {
        oldDependency = pkgs.gst_all_1.gstreamer.out;
        newDependency = (pkgs.gst_all_1.gstreamer.overrideAttrs (old: {
          postFixup = (old.postFixup or "") + ''
            rm -f $out/libexec/gstreamer-1.0/gst-plugins-doc-cache-generator
          '';
        })).out;
      }
      {
        # xdg-desktop-portal links libflatpak; drop flatpak's Python debug helpers.
        oldDependency = pkgs.flatpak.out;
        newDependency = (pkgs.flatpak.overrideAttrs (old: {
          # Before fixup, so no wrapper or debug-info links point at them.
          postInstall = (old.postInstall or "") + ''
            rm -f $out/bin/flatpak-bisect $out/bin/flatpak-coredumpctl
            rm -f $out/share/flatpak/triggers/gtk-icon-cache.trigger
          '';
        })).out;
      }
    ];
    # Xwayland pulls GTK 3 through libdecor; MinOS apps (COSMIC, Craft/egui) are Wayland-native.
    services.desktopManager.cosmic.xwayland.enable = lib.mkForce false;
    # Immutable squashfs store: images are rebuilt from the flake, never in place.
    system.disableInstallerTools = true;
  })
  {
    services.desktopManager.cosmic.enable = true;
    services.displayManager.cosmic-greeter.enable = true;

    # Auto-open MinOS AI (onboarding on first run) on COSMIC login
    environment.etc."xdg/autostart/com.minos.Launcher.desktop".text = ''
      [Desktop Entry]
      Type=Application
      Name=MinOS AI
      Exec=${self.packages.${system}.minos-launcher}/bin/minos-launcher --background
      OnlyShowIn=COSMIC;
      X-GNOME-Autostart-enabled=true
    '';

    environment.cosmic.excludePackages =
      lib.optionals cfg.hudBridge (with pkgs; [
        cosmic-files
        cosmic-edit
        cosmic-term
        cosmic-player
      ]);

    environment.systemPackages =
      with pkgs;
      [
        pop-launcher
        self.packages.${system}.cosmic-applet-uxp
        uxpAppletDesktop
        (lib.hiPrio minosPanelLayouts)
        libnotify # notify-send, for the applet and launcher
      ]
      ++ lib.optionals cfg.hudBridge [
        cosmicHudBundle
      ]
      ++ lib.optionals cfg.replaceLauncher [
        self.packages.${system}.minos-launcher
        minosLauncherDesktop
        minosSettingsDesktop
        (lib.hiPrio minosSystemActions)
      ];
  }
  ]);
}
