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
    in
    {
      nixosModules = {
        default = import ./nixos/modules { inherit self craftInputs; };
        minos = self.nixosModules.default;
      };

      packages = forAllSystems (pkgs: {
        uxp-mcp-bridge = pkgs.rustPlatform.buildRustPackage {
          pname = "uxp-mcp-bridge";
          version = "0.1.0";
          src = ./.;
          cargoLock.lockFile = ./Cargo.lock;
          buildAndTestSubdir = "crates/uxp-mcp-bridge";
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
