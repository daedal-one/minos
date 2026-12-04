{ craftInputs }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.craftApps;
  runtimeLibs = with pkgs; [
    wayland
    libxkbcommon
    vulkan-loader
    libGL
    fontconfig
    freetype
    xorg.libX11
    xorg.libXcursor
    xorg.libXi
    xorg.libXrandr
  ];
  mkCraftApp =
    name: src:
    pkgs.rustPlatform.buildRustPackage {
      pname = name;
      version = "unstable";
      inherit src;
      cargoLock.lockFile = "${src}/Cargo.lock";
      nativeBuildInputs = [
        pkgs.pkg-config
        pkgs.makeWrapper
      ];
      buildInputs = runtimeLibs;
      doCheck = false;
      postFixup = ''
        for bin in "$out"/bin/*; do
          wrapProgram "$bin" --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath runtimeLibs}"
        done
      '';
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
      default = [ "pdfcraft" ];
      description = "Subset of ArtCraft applications to install (defaults to pdfcraft for fast VM builds; add photocraft, vectorcraft, wordcraft as needed).";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = map (name: selected.${name}) cfg.apps;

    # Ensure standard fonts are discoverable by egui / Craft typography engines
    fonts.fontDir.enable = true;
  };
}
