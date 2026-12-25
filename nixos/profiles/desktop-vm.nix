# Interactive graphical MinOS COSMIC VM profile (Wayland + virtio-gpu + auto-login).
{ self }:
{ lib, pkgs, modulesPath, ... }:
let
  system = pkgs.stdenv.hostPlatform.system;
in
{
  imports = [
    (modulesPath + "/virtualisation/qemu-vm.nix")
    self.nixosModules.default
  ];

  networking.hostName = "minos-desktop";

  # Full COSMIC desktop + MinOS UXP + binaries
  minos.bootSplash.enable = lib.mkDefault true;
  minos.cosmic.enable = true;
  minos.uxp.enable = true;
  minos.uxp.fabric = {
    enable = true;
    agentPackage = self.packages.${system}.uxp-agent;
    fsdPackage = self.packages.${system}.uxp-fsd;
    rdsPackage = self.packages.${system}.uxp-rds;
  };
  # Toggle to true when building with Craft apps included (adds Rust build time on first build)
  minos.craftApps.enable = lib.mkDefault false;

  minos.appStore.enable = lib.mkDefault true;
  minos.browser.enable = lib.mkDefault true;

  # Software/virtio-gpu Wayland compatibility inside QEMU VMs (HVF & TCG)
  environment.sessionVariables = {
    WLR_NO_HARDWARE_CURSORS = "1";
    LIBGL_ALWAYS_SOFTWARE = "1";
    COSMIC_DATA_CONTROL_ENABLED = "1";
  };

  # Interactive test user with passwordless login & wheel access
  users.users.minos = {
    isNormalUser = true;
    description = "MinOS User";
    extraGroups = [ "wheel" "video" "audio" "networkmanager" ];
    initialPassword = "minos";
  };
  security.sudo.wheelNeedsPassword = false;

  # Never auto-suspend inside a QEMU VM (ACPI sleep blanks virtio-gpu scanout over VNC/SPICE).
  systemd.targets.sleep.enable = false;
  systemd.targets.suspend.enable = false;
  systemd.targets.hibernate.enable = false;
  systemd.targets.hybrid-sleep.enable = false;

  environment.systemPackages = with pkgs; [
    self.packages.${system}.uxp-mcp-bridge
    self.packages.${system}.minos-launcher
    self.packages.${system}.cosmic-applet-uxp
    jq
  ];

  virtualisation = {
    memorySize = 4096;
    cores = 4;
    graphics = true;
    resolution = { x = 1440; y = 900; };
    qemu.options = [
      "-device virtio-gpu-pci"
      "-device virtio-keyboard-pci"
      "-device virtio-tablet-pci"
    ];
  };

  system.stateVersion = "26.05";
}
