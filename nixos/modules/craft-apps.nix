{ craftInputs }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.craftApps;
  sandbox = import ../lib/sandbox-app { inherit pkgs; };

  # uxp-mcp-bridge's live-control ports. Only PhotoCraft implements the token it authenticates
  # with; the others get no control server at all.
  liveControl = {
    photocraft = {
      name = "photocraft";
      port = 41701;
    };
  };

  # No network, audio or home directory: files come from the file chooser and the command line.
  sandboxed =
    name: package:
    sandbox {
      inherit package;
      appId = "ai.storyteller.${name}";
      gui = [ name ];
      cli = [ "${name}-cli" ];
      # Printing goes to the CUPS daemon's local socket.
      readOnlyPaths = lib.optional config.services.printing.enable "/run/cups/cups.sock";
      control = liveControl.${name} or null;
    };

  # Libraries egui/wgpu/winit dlopen at runtime (Wayland-only; MinOS disables Xwayland).
  runtimeLibs = with pkgs; [
    wayland
    libxkbcommon
    vulkan-loader
    libGL
    fontconfig
    freetype
  ];

  # Interface translations embedded at build time (`CRAFT_I18N_DIR`), pinned per app by the
  # `craft-i18n.rev` file in each source tree. Optional upstream: without it the UI is English.
  craftI18nFor =
    src:
    let
      revFile = "${src}/craft-i18n.rev";
    in
    if builtins.pathExists revFile then
      builtins.fetchGit {
        url = "https://github.com/storytold/craft-i18n";
        rev = lib.removeSuffix "\n" (builtins.readFile revFile);
        allRefs = true;
      }
    else
      null;

  mkCraftApp =
    name: src:
    {
      # Set for apps whose Cargo.lock has the same crate name+version from two git revisions
      # (importCargoLock vendors by name-version and collides); fetchCargoVendor keeps each
      # git source separate but needs a fixed-output hash.
      cargoHash ? null,
      extraPreBuild ? "",
    }:
    let
      i18n = craftI18nFor src;
    in
    pkgs.rustPlatform.buildRustPackage ({
      pname = name;
      version = "unstable-${builtins.substring 0 8 (src.rev or "local")}";
      inherit src;

    }
    // (
      if cargoHash != null then
        { inherit cargoHash; }
      else
        {
          # storytold/craft-libs (and friends) are git dependencies pinned by `rev` in the
          # upstream Cargo.lock; builtins.fetchGit resolves them without per-crate outputHashes.
          cargoLock = {
            lockFile = "${src}/Cargo.lock";
            allowBuiltinFetchGit = true;
          };
        }
    )
    // {

      # Only the GUI app and its CLI (the `craft.<app>.invoke` MCP tools spawn `<app>-cli`).
      cargoBuildFlags = [
        "-p"
        name
        "-p"
        "${name}-cli"
      ];
      doCheck = false;

      nativeBuildInputs = with pkgs; [
        pkg-config
        makeWrapper
        cmake
        perl
      ];
      buildInputs = runtimeLibs ++ (with pkgs; [
        dbus
        openssl
        cups
      ]);

      env = {
        CARGO_NET_OFFLINE = "true";
      }
      # Disable fat LTO + single-CGU on aarch64 (faster & avoids OOM under 8 GiB / qemu-user),
      # while keeping upstream fat LTO enabled on x86_64.
      // lib.optionalAttrs pkgs.stdenv.hostPlatform.isAarch64 {
        CARGO_PROFILE_RELEASE_LTO = "false";
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "8";
      }
      // lib.optionalAttrs (i18n != null) { CRAFT_I18N_DIR = "${i18n}"; };

      # Upstream `[patch.crates-io]` lists git forks some crates never resolve to (Cargo.lock
      # records them as `[[patch.unused]]`, e.g. egui_demo_lib). Vendoring skips those, then
      # cargo rejects a patch whose source lacks the crate. Drop such patches and their
      # `[[patch.unused]]` records. Runs in preBuild: after cargoSetupHook has compared
      # Cargo.lock with the vendored copy, before cargo resolves.
      preBuild = ''
        # Bundled AWS-LC built with -DBORINGSSL_NO_STATIC_INITIALIZER (from the app's
        # .cargo/config.toml); nixpkgs' cargoSetupHook would force the system library, which
        # pdfcraft cannot use (storytold/pdfcraft#2916). Same fix as nixpkgs' pdfcraft.
        unset AWS_LC_SYS_USE_SYSTEM

        # No upstream opt-out for the startup update check (storytold/craft-libs#492);
        # updates come through the NixOS closure instead.
        main=apps/${name}/src/main.rs
        if [ -f "$main" ] && grep -q 'set_startup_update_check(!is_nightly())' "$main"; then
          sed -i 's/set_startup_update_check(!is_nightly())/set_startup_update_check(false)/' "$main"
        fi

        unused=$( (grep -A1 '^\[\[patch\.unused\]\]' Cargo.lock || true) | sed -n 's/^name = "\(.*\)"$/\1/p' | sort -u )
        for n in $unused; do
          echo "craft-apps: dropping unused [patch] entry for $n"
          sed -i "/^\[patch\./,\$ { /^$n = { git/d; }" Cargo.toml
        done
        if [ -n "$unused" ]; then
          # [[patch.unused]] blocks always trail the [[package]] list.
          sed -i '/^\[\[patch\.unused\]\]/,$d' Cargo.lock
          sed -i -e :a -e '/^\n*$/{$d;N;ba' -e '}' Cargo.lock
        fi
      '' + extraPreBuild;

      postInstall = ''
        pkg=packaging/linux
        for f in $pkg/*.desktop; do
          [ -e "$f" ] && install -Dm644 "$f" "$out/share/applications/$(basename "$f")"
        done
        for f in $pkg/*.mime.xml; do
          [ -e "$f" ] && install -Dm644 "$f" "$out/share/mime/packages/$(basename "$f" .mime.xml).xml"
        done
        if [ -d assets/app-icon/hicolor ]; then
          mkdir -p "$out/share/icons"
          cp -R assets/app-icon/hicolor "$out/share/icons/"
        fi
        [ -e NOTICE ] && install -Dm644 NOTICE "$out/share/doc/${name}/NOTICE" || true
      '';

      postFixup = ''
        for bin in "$out"/bin/*; do
          wrapProgram "$bin" \
            --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath runtimeLibs}"
        done
      '';

      meta = {
        description = "ArtCraft ${name} (storytold) — native Rust/egui app with ${name}-cli";
        mainProgram = name;
        platforms = lib.platforms.linux;
      };
    });

  # Built from this flake's pinned storytold inputs (newest upstream; compiles locally).
  flakePinned = {
    photocraft = mkCraftApp "photocraft" craftInputs.photocraft { };
    vectorcraft = mkCraftApp "vectorcraft" craftInputs.vectorcraft { };
    wordcraft =
      let
        harfbuzzSrc = builtins.fetchGit {
          url = "https://github.com/storytold/harfbuzz.git";
          rev = "f32ed1e548eaa8852bff47e49a90629a013a2faa";
          allRefs = true;
        };
      in
      mkCraftApp "wordcraft" craftInputs.wordcraft {
        # harfbuzz-subset-sys/build.rs compiles ../../src/harfbuzz-subset.cc relative to its
        # vendored crate dir (/build/cargo-vendor-dir/harfbuzz-subset-sys-*), resolving to /build/src.
        extraPreBuild = ''
          ln -sfn "${harfbuzzSrc}/src" "$NIX_BUILD_TOP/src"
        '';
      };
    # Cargo.lock has winprint 0.2.1 from two storytold/winprint.rs revisions.
    pdfcraft = mkCraftApp "pdfcraft" craftInputs.pdfcraft {
      cargoHash = "sha256-ApY6da+k1K9+YXFKyxy+xgxK+20Y5Kf/mk5SiO9CIIU=";
    };
  };

  # nixpkgs' own packages: prebuilt on cache.nixos.org (x86_64 and aarch64), maintained
  # recipes with craft-fonts embedded; each ships the GUI, `<app>-cli` and a .desktop entry.
  fromNixpkgs = {
    inherit (pkgs)
      photocraft
      vectorcraft
      wordcraft
      pdfcraft
      ;
  };

  selected = if cfg.source == "nixpkgs" then fromNixpkgs else flakePinned;
in
{
  options.minos.craftApps = {
    enable = lib.mkEnableOption "Curated ArtCraft (storytold) native Rust apps";
    source = lib.mkOption {
      type = lib.types.enum [
        "nixpkgs"
        "flake-pinned"
      ];
      default = "nixpkgs";
      description = ''
        Where the apps come from. `nixpkgs`: the prebuilt nixpkgs packages (no local compile).
        `flake-pinned`: build the storytold sources pinned in this flake's inputs (newer
        upstream, roughly an hour of compiling per app; needs ~8 GB RAM with max-jobs = 1).
      '';
    };
    apps = lib.mkOption {
      type = lib.types.listOf (lib.types.enum (builtins.attrNames flakePinned));
      default = [
        "pdfcraft"
        "vectorcraft"
      ];
      description = ''
        ArtCraft applications to install. Each provides its GUI (with .desktop entry, icons
        and MIME types) and `<app>-cli` on $PATH for uxp-mcp-bridge's `craft.<app>.invoke`.
      '';
    };
    packages = lib.mkOption {
      type = lib.types.attrsOf lib.types.package;
      readOnly = true;
      default = selected;
      description = "The ArtCraft packages for the selected `source`, unsandboxed (for `nix build` of one app).";
    };
    flakePinnedPackages = lib.mkOption {
      type = lib.types.attrsOf lib.types.package;
      readOnly = true;
      default = flakePinned;
      description = "ArtCraft packages built from this flake's pinned storytold inputs.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = map (name: sandboxed name selected.${name}) cfg.apps;
    xdg.mime.enable = true;

    # Ensure standard fonts are discoverable by egui / Craft typography engines
    fonts.fontDir.enable = true;
  };
}
