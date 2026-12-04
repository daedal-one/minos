{ craftInputs }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.craftApps;
  mkCraftApp =
    name: src:
    pkgs.rustPlatform.buildRustPackage {
      pname = name;
      version = "unstable";
      inherit src;
      cargoLock.lockFile = "${src}/Cargo.lock";
      doCheck = false;
    };
  selected = {
    photocraft = mkCraftApp "photocraft" craftInputs.photocraft;
    vectorcraft = mkCraftApp "vectorcraft" craftInputs.vectorcraft;
    wordcraft = mkCraftApp "wordcraft" craftInputs.wordcraft;
    pdfcraft = mkCraftApp "pdfcraft" craftInputs.pdfcraft;
  };
in
{
  options.minos.craftApps = {
    enable = lib.mkEnableOption "Curated ArtCraft (storytold) native Rust apps";
    apps = lib.mkOption {
      type = lib.types.listOf (lib.types.enum (builtins.attrNames selected));
      default = [ "photocraft" "vectorcraft" "wordcraft" "pdfcraft" ];
      description = "Subset of ArtCraft applications to install.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = map (name: selected.${name}) cfg.apps;

    # Ensure standard fonts are discoverable by egui / Craft typography engines
    fonts.fontDir.enable = true;
  };
}
