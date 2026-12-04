{ craftInputs }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.craftApps;
  system = pkgs.stdenv.hostPlatform.system;
  selected = {
    photocraft = craftInputs.photocraft.packages.${system}.default;
    vectorcraft = craftInputs.vectorcraft.packages.${system}.default;
    wordcraft = craftInputs.wordcraft.packages.${system}.default;
    pdfcraft = craftInputs.pdfcraft.packages.${system}.default;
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
