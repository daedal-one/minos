# Bare-metal MinOS NixOS profile:
# Combines the MinOS desktop stack (COSMIC + UXP + PipeWire + hardware firmware) with verified
# bare-metal two-partition storage, systemd-initrd store mounting, TPM2 auto-unlock, systemd-homed,
# and hybrid HTTPS + UXP OTA updates.
{ self }:
{ lib, pkgs, modulesPath, ... }:
let
  system = pkgs.stdenv.hostPlatform.system;
  isx86 = pkgs.stdenv.hostPlatform.isx86_64;
  uxpBootPkg = self.packages.${system}.uxp-boot;
in
{
  imports = [
    (modulesPath + "/profiles/minimal.nix")
    self.nixosModules.default
  ];

  networking.hostName = lib.mkDefault "minos";
  networking.networkmanager.enable = true;

  # Physical laptop/PC firmware, microcode, GPU acceleration, Bluetooth, power, and PipeWire audio.
  hardware.enableRedistributableFirmware = lib.mkDefault true;
  hardware.cpu.intel.updateMicrocode = lib.mkDefault isx86;
  hardware.cpu.amd.updateMicrocode = lib.mkDefault isx86;
  hardware.graphics.enable = lib.mkDefault true;
  hardware.bluetooth.enable = lib.mkDefault true;

  security.rtkit.enable = lib.mkDefault true;
  services.pipewire = {
    enable = lib.mkDefault true;
    alsa.enable = lib.mkDefault true;
    alsa.support32Bit = lib.mkDefault isx86;
    pulse.enable = lib.mkDefault true;
    wireplumber.enable = lib.mkDefault true;
  };
  services.upower.enable = lib.mkDefault true;
  services.power-profiles-daemon.enable = lib.mkDefault true;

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

  minos.bootSplash.enable = lib.mkDefault true;

  minos.updates = {
    enable = lib.mkDefault true;
  };
  minos.machineConfig.enable = lib.mkDefault true;

  minos.cosmic.enable = lib.mkDefault true;
  minos.cosmic.pureRust = lib.mkDefault true;
  minos.uxp = {
    enable = lib.mkDefault true;
    fabric = {
      enable = lib.mkDefault true;
      agentPackage = lib.mkDefault self.packages.${system}.uxp-agent;
      fsdPackage = lib.mkDefault self.packages.${system}.uxp-fsd;
      rdsPackage = lib.mkDefault self.packages.${system}.uxp-rds;
    };
    voice.enable = lib.mkDefault true;
  };
  # The adapted COSMIC forks pinned in flake.nix (compiled at image build time).
  minos.craftApps = {
    enable = lib.mkDefault true;
    source = lib.mkDefault "flake-pinned";
    apps = lib.mkDefault [ "pdfcraft" "vectorcraft" "photocraft" "wordcraft" ];
  };
  minos.agentShell.enable = lib.mkDefault true;
  minos.appStore.enable = lib.mkDefault true;
  minos.browser.enable = lib.mkDefault true;
  # Only logs what it would refuse: `journalctl -b -g 'avc: +denied'`.
  minos.selinux.enable = lib.mkDefault true;
  # Does nothing without a reader and an enrolled finger.
  minos.fingerprint.enable = lib.mkDefault true;
  # VA-API on Intel (AMD's driver ships with Mesa).
  hardware.graphics.extraPackages = lib.optionals isx86 [ pkgs.intel-media-driver ];

  environment.sessionVariables = {
    COSMIC_DATA_CONTROL_ENABLED = "1";
  };

  # Any process in the session (agents included) could otherwise become root silently. The few
  # unprivileged actions that need root have unit-scoped polkit rules (modules/updates.nix).
  security.sudo.wheelNeedsPassword = lib.mkDefault true;

  nix.enable = false;
  users.mutableUsers = false;
  # Interactive wheel users are provisioned as encrypted systemd-homed profiles by `minos-install`;
  # keep root password-locked (`!`) while satisfying NixOS's static-account lockout assertion.
  users.users.root.hashedPassword = "!";
  users.allowNoPasswordLogin = true;
  i18n.supportedLocales = lib.mkDefault [ "all" ];
  system.stateVersion = "26.05";
}
