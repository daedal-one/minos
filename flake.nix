{
  description = "MinOS — COSMIC-based, UXP-native, AI-native desktop";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

    # Clean COSMIC-themed ArtCraft forks (daedal-one) — pinned individually
    photocraft = {
      url = "github:daedal-one/photocraft/cosmic-minos";
      flake = false;
    };
    vectorcraft = {
      url = "github:daedal-one/vectorcraft/cosmic-minos";
      flake = false;
    };
    wordcraft = {
      url = "github:daedal-one/wordcraft/cosmic-minos";
      flake = false;
    };
    pdfcraft = {
      url = "github:daedal-one/pdfcraft/cosmic-minos";
      flake = false;
    };
    craft-ai-integrations = {
      url = "github:storytold/craft-ai-integrations";
      flake = false;
    };
    uxp = {
      url = "path:../UXP";
      flake = false;
    };
    cosmic-greeter = {
      url = "path:../cosmic-greeter";
      flake = false;
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      photocraft,
      vectorcraft,
      wordcraft,
      pdfcraft,
      craft-ai-integrations,
      uxp,
      cosmic-greeter,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      craftInputs = {
        inherit
          photocraft
          vectorcraft
          wordcraft
          pdfcraft
          craft-ai-integrations
          ;
      };

      # Only what cargo needs: edits to nixos/, scripts/ or docs/ must not rebuild the crates.
      crateSrc = nixpkgs.lib.fileset.toSource {
        root = ./.;
        fileset = nixpkgs.lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./crates
        ];
      };

      # Programs the agent sandbox is built from, fixed at build time so that no `$PATH` an
      # agent can influence picks them.
      sandboxEnv = pkgs: {
        MINOS_SANDBOX_BWRAP = "${pkgs.bubblewrap}/bin/bwrap";
        MINOS_SANDBOX_PASTA = "${pkgs.passt}/bin/pasta";
        MINOS_SANDBOX_IP = "${pkgs.iproute2}/bin/ip";
        MINOS_SANDBOX_HELPER = "${mkCrate pkgs "minos-sandbox"}/bin/minos-sandbox-helper";
        # pasta forwards this address to the host's resolver.
        MINOS_SANDBOX_RESOLV_CONF = "${pkgs.writeText "minos-sandbox-resolv.conf" "nameserver 192.0.2.3\n"}";
      };

      mkCrate =
        pkgs: name:
        pkgs.rustPlatform.buildRustPackage {
          pname = name;
          version = "0.1.0";
          src = crateSrc;
          cargoLock = {
            lockFile = ./Cargo.lock;
            allowBuiltinFetchGit = true;
          };
          cargoBuildFlags = [ "-p" name ];
          cargoTestFlags = [ "-p" name ];
          env = nixpkgs.lib.optionalAttrs (name != "minos-sandbox") (sandboxEnv pkgs);
        };

      mkCosmicCrate =
        pkgs: name:
        let
          runtimeLibs = with pkgs; [
            wayland
            libxkbcommon
            vulkan-loader
            libGL
            fontconfig
            freetype
            expat
          ];
          # Copy COSMIC's default theme RON configs (`com.system76.CosmicTheme.Dark`, `.Light`,
          # `.Mode`, `CosmicComp`) without pulling the `cosmic-settings` binary into closures.
          cosmicFallbackThemes = pkgs.runCommand "minos-cosmic-fallback-themes" { } ''
            mkdir -p "$out/share"
            cp -rL "${pkgs.cosmic-settings}/share/cosmic" "$out/share/cosmic"
          '';
        in
        pkgs.rustPlatform.buildRustPackage {
          pname = name;
          version = "0.1.0";
          src = crateSrc;
          cargoLock = {
            lockFile = ./Cargo.lock;
            allowBuiltinFetchGit = true;
          };
          nativeBuildInputs = with pkgs; [
            pkg-config
            cmake
            makeWrapper
          ];
          buildInputs = runtimeLibs;
          # The launcher links the bridge's providers, which build sandboxes.
          env = sandboxEnv pkgs;
          cargoBuildFlags = [ "-p" name "--features" "cosmic-ui" ];
          cargoTestFlags = [ "-p" name ];
          postFixup = ''
            wrapProgram "$out/bin/${name}" \
              --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath runtimeLibs}" \
              --suffix XDG_DATA_DIRS : "${cosmicFallbackThemes}/share:${pkgs.cosmic-icons}/share"
          '';
        };

      mkCosmicGreeter =
        pkgs:
        let
          cleanGreeterSrc = pkgs.lib.cleanSourceWith {
            src = cosmic-greeter;
            filter = name: _type:
              let
                base = baseNameOf (toString name);
              in
              !(base == "target" || base == ".git");
          };
        in
        pkgs.rustPlatform.buildRustPackage {
          pname = "cosmic-greeter";
          version = "1.12.0-minos";
          src = cleanGreeterSrc;

          cargoLock = {
            lockFile = "${cosmic-greeter}/Cargo.lock";
            allowBuiltinFetchGit = true;
          };

          postPatch = ''
            substituteInPlace src/greeter.rs --replace-fail '/usr/bin/env' '${pkgs.lib.getExe' pkgs.coreutils "env"}'
            substituteInPlace src/greeter.rs --replace-fail '"orca"' '"${pkgs.lib.getExe pkgs.orca}"'
          '';

          buildNoDefaultFeatures = true;
          cargoBuildFlags = [ "--workspace" ];
          buildFeatures = [
            "logind"
            "systemd"
            "upower"
            "networkmanager"
          ];

          doCheck = false;
          env.VERGEN_GIT_SHA = "minos";

          nativeBuildInputs = with pkgs; [
            rustPlatform.bindgenHook
            cmake
            just
            libcosmicAppHook
          ];

          buildInputs = with pkgs; [
            cosmic-randr
            dav1d
            libinput
            linux-pam
            udev
            orca
          ];

          dontUseJustBuild = true;
          dontUseJustCheck = true;

          justFlags = [
            "--set"
            "prefix"
            (placeholder "out")
            "--set"
            "cargo-target-dir"
            "target/${pkgs.stdenv.hostPlatform.rust.cargoShortTarget}"
          ];

          preFixup = ''
            libcosmicAppWrapperArgs+=(
              --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.cosmic-randr ]}
              --set-default X11_BASE_RULES_XML ${pkgs.xkeyboard_config}/share/X11/xkb/rules/base.xml
              --set-default X11_EXTRA_RULES_XML ${pkgs.xkeyboard_config}/share/X11/xkb/rules/base.extras.xml
            )
          '';

          meta.mainProgram = "cosmic-greeter";
        };

      mkDistdBoot =
        system:
        nixpkgs.lib.nixosSystem {
          inherit system;
          modules = [ (import ./nixos/profiles/distd-boot.nix { inherit self; }) ];
        };

      mkDesktopVm =
        system:
        nixpkgs.lib.nixosSystem {
          inherit system;
          modules = [ (import ./nixos/profiles/desktop-vm.nix { inherit self; }) ];
        };

      mkDesktopHvf =
        system:
        nixpkgs.lib.nixosSystem {
          inherit system;
          modules = [ (import ./nixos/profiles/desktop-hvf.nix { inherit self; }) ];
        };

      mkBareMetal =
        system:
        nixpkgs.lib.nixosSystem {
          inherit system;
          modules = [
            (import ./nixos/profiles/bare-metal.nix { inherit self; })
            # The image trusts every key in this folder. The tests sign with keys of their own.
            { minos.updates.publisherPublicKeys = nixpkgs.lib.filesystem.listFilesRecursive ./nixos/keys; }
          ];
        };

      mkReleaseArtifacts =
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        import ./nixos/lib/release-builder.nix {
          inherit pkgs;
          lib = nixpkgs.lib;
          bareMetalConfig = (mkBareMetal system).config;
          uxpBoot = self.packages.${system}.uxp-boot;
          generation = 1;
        };

      mkInstallerSystem =
        {
          system,
          repoPath ?
            let
              envRepo = builtins.getEnv "MINOS_INSTALLER_REPO";
            in
            if envRepo != "" then /. + envRepo else null,
        }:
        nixpkgs.lib.nixosSystem {
          inherit system;
          modules = [
            (import ./nixos/profiles/installer.nix {
              inherit self;
              releaseArtifacts = mkReleaseArtifacts system;
              customRepo = repoPath;
            })
          ];
        };
    in
    {
      lib = {
        mkSignedInstallerIso = mkInstallerSystem;
        inherit mkReleaseArtifacts;
      };

      nixosModules = {
        default = import ./nixos/modules { inherit self craftInputs; };
        minos = self.nixosModules.default;
      };

      nixosConfigurations = {
        minos-distd-aarch64 = mkDistdBoot "aarch64-linux";
        minos-distd-x86_64 = mkDistdBoot "x86_64-linux";
        minos-desktop-aarch64 = mkDesktopVm "aarch64-linux";
        minos-desktop-x86_64 = mkDesktopVm "x86_64-linux";
        minos-hvf-aarch64 = mkDesktopHvf "aarch64-linux";
        minos-bare-metal-aarch64 = mkBareMetal "aarch64-linux";
        minos-bare-metal-x86_64 = mkBareMetal "x86_64-linux";
        minos-installer-x86_64 = mkInstallerSystem { system = "x86_64-linux"; };
      };

      packages = forAllSystems (pkgs:
        let
          system = pkgs.stdenv.hostPlatform.system;
          uxpPkgs = import ./nixos/lib/uxp-packages.nix { inherit pkgs uxp; };
          boot = (mkDistdBoot system).config;
          desktop = (mkDesktopVm system).config;
          hvf = (mkDesktopHvf system).config;
          release = mkReleaseArtifacts system;
          installer = (mkInstallerSystem { inherit system; }).config;
          hvfClosure = pkgs.closureInfo { rootPaths = [ hvf.system.build.toplevel ]; };
          # Pack /nix/store paths directly into a read-only squashfs image (zero cp -a, ~20s build!)
          hvfDisk = pkgs.runCommand "minos-hvf-store-squashfs" {
            nativeBuildInputs = [ pkgs.squashfsTools ];
          } ''
            mkdir -p "$out"
            mksquashfs $(cat ${hvfClosure}/store-paths) "$out/nixos.img" \
              -keep-as-directory \
              -all-root \
              -comp zstd \
              -Xcompression-level 3 \
              -processors 4 \
              -no-progress
          '';
        in
        {
          inherit (uxpPkgs) uxp-agent uxp-fsd uxp-rds uxp-guest-gateway uxp-keyd;
          uxp-boot = (mkCrate pkgs "uxp-boot").overrideAttrs (old: {
            # zstd-sys links the system zstd under nixpkgs' Rust builder.
            nativeBuildInputs = (old.nativeBuildInputs or [ ]) ++ [ pkgs.pkg-config ];
            buildInputs = (old.buildInputs or [ ]) ++ [ pkgs.zstd ];
            nativeCheckInputs = (old.nativeCheckInputs or [ ]) ++ [
              pkgs.openssl
              pkgs.efitools
              pkgs.sbsigntool
            ];
          });
          # Developer system extensions, ready for scripts/publish-extension.sh.
          inherit (import ./nixos/lib/dev-extensions.nix { inherit pkgs; })
            dev-core
            dev-tracing
            dev-containers
            dev-hardware
            ;
          minos-installer = mkCrate pkgs "minos-installer";
          bare-metal-erofs = release.erofsBundle;
          bare-metal-uki = release.uki;
          bare-metal-rescue-uki = release.rescueUki;
          bare-metal-repo = release.bootstrapRepo;
          installer-iso = installer.system.build.isoImage;
          uxp-mcp-bridge = mkCrate pkgs "uxp-mcp-bridge";
          uxp-clipd = mkCrate pkgs "uxp-clipd";
          minos-sandbox = mkCrate pkgs "minos-sandbox";
          minos-harness = mkCrate pkgs "minos-harness";
          minosd = mkCrate pkgs "minosd";
          minos-agentshell-session = mkCrate pkgs "minos-agentshell-session";
          minos-agentshell-web =
            let
              webPath = ./. + "/apps/agentshell";
            in
            if builtins.pathExists webPath then
              let
                webSrc = builtins.path {
                  path = webPath;
                  name = "minos-agentshell-web-src";
                };
              in
              pkgs.runCommand "minos-agentshell-web" { } ''
                mkdir -p "$out"
                cp -a ${webSrc}/. "$out/"
              ''
            else
              pkgs.runCommand "minos-agentshell-web-placeholder" { } ''
                mkdir -p "$out"
                printf '%s\n' '<!doctype html><html><head><meta charset="utf-8"><title>MinOS AgentShell</title></head><body>MinOS AgentShell placeholder</body></html>' > "$out/index.html"
              '';
          # ArtCraft apps built from the storytold revisions pinned in flake.lock (the HVF
          # profile defaults to nixpkgs' prebuilt ones; see minos.craftApps.source).
          inherit (hvf.minos.craftApps.flakePinnedPackages) pdfcraft vectorcraft photocraft wordcraft;
          minos-launcher = mkCosmicCrate pkgs "minos-launcher";
          cosmic-applet-uxp = mkCosmicCrate pkgs "cosmic-applet-uxp";
          cosmic-greeter = mkCosmicGreeter pkgs;
          # Only the two GUI binaries (`uxp-approve-screen` on VT12 and `uxp-consent-dialog` in
          # COSMIC / AgentShell) draw; `uxp-approve` runs privileged VT/ops helpers unwrapped.
          uxp-approve = (mkCosmicCrate pkgs "uxp-approve").overrideAttrs (old: {
            env = { };
            # The console's ops daemon checks passwords.
            buildInputs = old.buildInputs ++ [ pkgs.linux-pam ];
            postFixup =
              let
                wrapScreen = builtins.replaceStrings [ "/bin/uxp-approve\"" ] [ "/bin/uxp-approve-screen\"" ] old.postFixup;
                wrapDialog = builtins.replaceStrings [ "/bin/uxp-approve\"" ] [ "/bin/uxp-consent-dialog\"" ] old.postFixup;
              in
              wrapScreen + "\n" + wrapDialog;
          });
          desktop-vm = desktop.system.build.vm;
          desktop-hvf-artifacts = pkgs.linkFarm "minos-desktop-hvf-artifacts" [
            {
              name = "kernel";
              path = "${hvf.boot.kernelPackages.kernel}/${hvf.system.boot.loader.kernelFile}";
            }
            {
              name = "initrd";
              path = "${hvf.system.build.initialRamdisk}/${hvf.system.boot.loader.initrdFile}";
            }
            {
              name = "disk.img";
              path = "${hvfDisk}/nixos.img";
            }
            {
              name = "cmdline";
              path = pkgs.writeText "cmdline" (
                "init=${hvf.system.build.toplevel}/init "
                + builtins.concatStringsSep " " hvf.boot.kernelParams
              );
            }
          ];
          boot-system = boot.system.build.toplevel;
          boot-artifacts = pkgs.linkFarm "minos-distd-boot-artifacts" [
            {
              name = "kernel";
              path = "${boot.boot.kernelPackages.kernel}/${boot.system.boot.loader.kernelFile}";
            }
            {
              name = "initrd";
              path = "${boot.system.build.initialRamdisk}/${boot.system.boot.loader.initrdFile}";
            }
            {
              name = "system";
              path = boot.system.build.toplevel;
            }
            {
              name = "boot.json";
              path = pkgs.writeText "boot.json" (
                builtins.toJSON {
                  inherit system;
                  init = "${boot.system.build.toplevel}/init";
                  kernelParams = boot.boot.kernelParams;
                }
              );
            }
          ];
          default = self.packages.${system}.uxp-mcp-bridge;
        }
        // nixpkgs.lib.optionalAttrs (system == "x86_64-linux") (
          let
            pkgsAarch64 = nixpkgs.legacyPackages.aarch64-linux;
            crossRust = import ./nixos/lib/cross-rust.nix {
              pkgsBuild = pkgs;
              pkgsHost = pkgsAarch64;
            };
          in
          {
            # Native x86_64 rustc + cached aarch64 rust-std + cached aarch64 GCC linker
            # (zero LLVM/rustc rebuilds, zero QEMU during Rust compilation).
            cross-rust-toolchain = crossRust.crossRustc;

            # Native x86_64 -> aarch64 cross-compiled COSMIC HUD bundle (shared target dir, Wayland-only).
            cosmic-hud-bundle-aarch64-cross =
              let
                apps = [
                  {
                    name = "cosmic-files";
                    pkg = pkgsAarch64.cosmic-files;
                    packages = "cosmic-files cosmic-files-thumbnailer cosmic-files-applet";
                  }
                  {
                    name = "cosmic-edit";
                    pkg = pkgsAarch64.cosmic-edit;
                    packages = "";
                  }
                  {
                    name = "cosmic-term";
                    pkg = pkgsAarch64.cosmic-term;
                    packages = "";
                  }
                  {
                    name = "cosmic-player";
                    pkg = pkgsAarch64.cosmic-player;
                    packages = "";
                  }
                ];
                targetBuildInputs = nixpkgs.lib.concatMap (a: a.pkg.buildInputs or [ ]) apps;
              in
              pkgs.stdenv.mkDerivation {
                pname = "minos-cosmic-hud-bundle-aarch64-cross";
                version = pkgsAarch64.cosmic-files.version;
                dontUnpack = true;
                dontConfigure = true;
                dontUseJustBuild = true;
                dontUseJustInstall = true;
                dontUseJustCheck = true;
                doCheck = false;

                nativeBuildInputs = [
                  crossRust.crossRustc
                  crossRust.cargo
                  crossRust.crossCc
                  pkgs.just
                  pkgs.pkg-config
                  pkgs.python3
                  pkgs.rustPlatform.bindgenHook
                  pkgs.makeWrapper
                ];

                env = crossRust.crossEnv // {
                  CARGO_NET_OFFLINE = "true";
                  PKG_CONFIG_PATH = crossRust.mkTargetPkgConfigPath targetBuildInputs;
                  # Ensure bindgen sees aarch64 headers when generating C bindings.
                  BINDGEN_EXTRA_CLANG_ARGS = "--target=${crossRust.targetTriple} --sysroot=${pkgsAarch64.glibc.dev}";
                };

                buildPhase = ''
                  runHook preBuild
                  mkdir -p "$NIX_BUILD_TOP/shared-target" "$out"
                  export CARGO_TARGET_DIR="$NIX_BUILD_TOP/shared-target"

                  build_cosmic_app() {
                    local name="$1" src="$2" vendor="$3" extra_pkgs="$4"
                    local app_dir="$NIX_BUILD_TOP/work/$name"
                    local vendor_dir="$NIX_BUILD_TOP/vendors/$name"
                    echo "=== Cross-building $name -> ${crossRust.targetTriple} (shared CARGO_TARGET_DIR) ==="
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

                    python3 ${./nixos/patches/apply-libcosmic-hud.py} "$vendor_dir" ${./nixos/patches/libcosmic_hud_bridge.rs}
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

                  ${nixpkgs.lib.concatMapStringsSep "\n" (a: ''
                    build_cosmic_app "${a.name}" "${a.pkg.src}" "${a.pkg.cargoDeps}" "${a.packages}"
                  '') apps}

                  runHook postBuild
                '';

                installPhase = ''
                  runHook preInstall
                  runHook postInstall
                '';
              };
          }
        ));

      checks = forAllSystems (pkgs: {
        minos-boot = import ./nixos/tests/minos-boot.nix {
          inherit pkgs self;
        };
        minos-update = import ./nixos/tests/minos-update.nix {
          inherit pkgs self;
        };
        installer-touch = import ./nixos/tests/installer-touch.nix {
          inherit pkgs self;
        };
        app-sandbox = import ./nixos/tests/app-sandbox {
          inherit pkgs self;
        };
        minos-agent-sandbox = import ./nixos/tests/agent-sandbox.nix {
          inherit pkgs self;
        };
        approval-screen = import ./nixos/tests/approval-screen {
          inherit pkgs self;
        };
        extensions-reboot = import ./nixos/tests/extensions-reboot.nix {
          inherit pkgs self;
        };
        minos-repositories = import ./nixos/tests/repositories.nix {
          inherit pkgs self;
        };
        approval-screen-homed = import ./nixos/tests/approval-screen-homed.nix {
          inherit pkgs self;
        };
        approval-screen-sleep = import ./nixos/tests/approval-screen-sleep.nix {
          inherit pkgs self;
        };
        rootless-podman = import ./nixos/tests/rootless-podman.nix {
          inherit pkgs self;
        };
        key-service = import ./nixos/tests/key-service.nix {
          inherit pkgs self;
        };
        first-boot-pairing = import ./nixos/tests/first-boot-pairing.nix {
          inherit pkgs self;
        };
        service-sandbox = import ./nixos/tests/service-sandbox.nix {
          inherit pkgs self;
        };
        updates-desktop = import ./nixos/tests/updates-desktop.nix {
          inherit pkgs self;
        };
        launcher-desktop = import ./nixos/tests/launcher-desktop.nix {
          inherit pkgs self;
        };
        minos-cli = import ./nixos/tests/minos-cli.nix { inherit pkgs; };
        login-scripts = pkgs.runCommand "minos-login-scripts" { } ''
          bash ${./nixos}/tests/login-scripts.sh
          touch $out
        '';
        boot-splash = import ./nixos/tests/boot-splash.nix { inherit pkgs; };
        cosmic-session = import ./nixos/tests/cosmic-session.nix { inherit pkgs; };
        agentshell-session = import ./nixos/tests/agentshell-session.nix { inherit pkgs self; };
        fingerprint-unlock = import ./nixos/tests/fingerprint-unlock.nix { inherit pkgs self; };
        cosmic-session-selinux-enforcing = import ./nixos/tests/cosmic-session.nix {
          inherit pkgs;
          selinux = "enforcing";
        };
        minos-update-selinux-enforcing = import ./nixos/tests/minos-update.nix {
          inherit pkgs self;
          selinux = "enforcing";
        };
        minos-agent-sandbox-selinux-enforcing = import ./nixos/tests/agent-sandbox.nix {
          inherit pkgs self;
          selinux = "enforcing";
        };
        app-sandbox-selinux-enforcing = import ./nixos/tests/app-sandbox {
          inherit pkgs self;
          selinux = "enforcing";
        };
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            rustc
            cargo
            rust-analyzer
            clippy
            rustfmt
            pkg-config
            cmake
            wayland
            libxkbcommon
            pipewire
          ];
        };
      });
    };
}
