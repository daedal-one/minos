# Bare-metal MinOS NixOS profile:
# Combines the MinOS desktop stack (COSMIC + UXP + ArtCraft) with verified bare-metal
# two-partition storage, systemd-initrd store mounting, TPM2 auto-unlock, and systemd-homed.
{ self }:
{ lib, pkgs, modulesPath, ... }:
let
  system = pkgs.stdenv.hostPlatform.system;
  uxpBootPkg =
    if self.packages.${system} ? uxp-boot then
      self.packages.${system}.uxp-boot
    else
      pkgs.rustPlatform.buildRustPackage {
        pname = "uxp-boot";
        version = "0.1.0";
        src = pkgs.lib.fileset.toSource {
          root = ../..;
          fileset = pkgs.lib.fileset.unions [
            ../../Cargo.toml
            ../../Cargo.lock
            ../../crates
          ];
        };
        cargoLock = {
          lockFile = ../../Cargo.lock;
          allowBuiltinFetchGit = true;
        };
        cargoBuildFlags = [
          "-p"
          "uxp-boot"
        ];
        cargoTestFlags = [
          "-p"
          "uxp-boot"
        ];
      };
in
{
  imports = [
    (modulesPath + "/profiles/minimal.nix")
    self.nixosModules.default
  ];

  networking.hostName = lib.mkDefault "minos";
  networking.networkmanager.enable = true;

  # Ensure Linux >= 6.9 for OverlayFS data-only lowerdir and FUSE passthrough.
  boot.kernelPackages = lib.mkDefault pkgs.linuxPackages_latest;
  boot.loader.grub.enable = false;

  # Impermanent ephemeral root rebuilt on every boot.
  fileSystems."/" = {
    device = "none";
    fsType = "tmpfs";
    options = [ "mode=0755" ];
    neededForBoot = true;
  };

  minos.bareMetal = {
    enable = true;
    bootPackage = uxpBootPkg;
    tpm2AutoUnlock = lib.mkDefault true;
    enableRescueUki = lib.mkDefault true;
  };

  minos.cosmic.enable = lib.mkDefault true;
  minos.cosmic.pureRust = lib.mkDefault true;
  minos.uxp.enable = lib.mkDefault true;
  minos.craftApps.enable = lib.mkDefault false;

  nix.enable = false;
  users.mutableUsers = false;
  i18n.supportedLocales = [ "en_US.UTF-8/UTF-8" ];
  system.stateVersion = "26.05";
}
