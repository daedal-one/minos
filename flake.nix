{
  description = "MinOS — COSMIC-based, UXP-native, AI-native desktop";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

    # Curated upstream ArtCraft (storytold) flakes — pinned individually for zero-patch tracking
    photocraft = {
      url = "github:storytold/photocraft";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    vectorcraft = {
      url = "github:storytold/vectorcraft";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    wordcraft = {
      url = "github:storytold/wordcraft";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    pdfcraft = {
      url = "github:storytold/pdfcraft";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    craft-ai-integrations = {
      url = "github:storytold/craft-ai-integrations";
      inputs.nixpkgs.follows = "nixpkgs";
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

      mkCrate =
        pkgs: name:
        pkgs.rustPlatform.buildRustPackage {
          pname = name;
          version = "0.1.0";
          src = ./.;
          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [ "-p" name ];
          cargoTestFlags = [ "-p" name ];
        };

      mkDistdBoot =
        system:
        nixpkgs.lib.nixosSystem {
          inherit system;
          modules = [ (import ./nixos/profiles/distd-boot.nix { inherit self; }) ];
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
      };

      packages = forAllSystems (pkgs:
        let
          system = pkgs.stdenv.hostPlatform.system;
          boot = (mkDistdBoot system).config;
        in
        {
          uxp-mcp-bridge = mkCrate pkgs "uxp-mcp-bridge";
          minos-launcher = mkCrate pkgs "minos-launcher";
          cosmic-applet-uxp = mkCrate pkgs "cosmic-applet-uxp";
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
            wayland
            libxkbcommon
            pipewire
          ];
        };
      });
    };
}
