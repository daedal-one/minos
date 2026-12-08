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
          cargoBuildFlags = [ "-p" name "--features" "cosmic-ui" ];
          cargoTestFlags = [ "-p" name ];
          postFixup = ''
            wrapProgram "$out/bin/${name}" \
              --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath runtimeLibs}"
          '';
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
    in
    {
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
      };

      packages = forAllSystems (pkgs:
        let
          system = pkgs.stdenv.hostPlatform.system;
          boot = (mkDistdBoot system).config;
          desktop = (mkDesktopVm system).config;
          hvf = (mkDesktopHvf system).config;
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
          uxp-mcp-bridge = mkCrate pkgs "uxp-mcp-bridge";
          uxp-clipd = mkCrate pkgs "uxp-clipd";
          # ArtCraft apps built from the storytold revisions pinned in flake.lock (the HVF
          # profile defaults to nixpkgs' prebuilt ones; see minos.craftApps.source).
          inherit (hvf.minos.craftApps.flakePinnedPackages) pdfcraft vectorcraft photocraft wordcraft;
          minos-launcher = mkCosmicCrate pkgs "minos-launcher";
          cosmic-applet-uxp = mkCosmicCrate pkgs "cosmic-applet-uxp";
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
        });

      checks = forAllSystems (pkgs: {
        minos-boot = import ./nixos/tests/minos-boot.nix {
          inherit pkgs self;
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
