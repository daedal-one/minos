# Native Apple Silicon QEMU HVF graphical MinOS COSMIC profile.
# Boots directly via `-kernel` + `-initrd` + `-drive file=disk.qcow2,if=virtio` (zero UEFI/virtiofsd friction).
{ self }:
{ lib, pkgs, ... }:
let
  system = pkgs.stdenv.hostPlatform.system;
in
{
  imports = [ self.nixosModules.default ];

  networking.hostName = "minos-desktop";
  networking.networkmanager.enable = true;

  boot.loader.grub.enable = false;
  boot.initrd.availableKernelModules = [
    "virtio_pci"
    "virtio_mmio"
    "virtio_blk"
    "virtio_net"
    "virtio_gpu"
    "squashfs"
  ];
  boot.kernelParams = [
    "console=ttyAMA0"
    "console=tty1"
  ];

  fileSystems."/" = {
    device = "none";
    fsType = "tmpfs";
    options = [ "mode=0755" ];
    neededForBoot = true;
  };
  fileSystems."/nix/store" = {
    device = "/dev/vda";
    fsType = "squashfs";
    options = [ "ro" ];
    neededForBoot = true;
  };
  boot.initrd.systemd.tmpfiles.settings."10-minos-root"."/sysroot/etc/os-release".f = {
    mode = "0644";
    argument = "ID=minos";
  };

  # Full COSMIC desktop + MinOS UXP + binaries
  minos.cosmic.enable = true;
  minos.uxp.enable = true;
  minos.craftApps.enable = lib.mkDefault false;

  # Hardware-independent Wayland/Mesa flags for virtio-gpu inside QEMU HVF
  environment.sessionVariables = {
    WLR_NO_HARDWARE_CURSORS = "1";
    LIBGL_ALWAYS_SOFTWARE = "1";
    COSMIC_DATA_CONTROL_ENABLED = "1";
  };

  users.users.minos = {
    isNormalUser = true;
    description = "MinOS User";
    extraGroups = [ "wheel" "video" "audio" "networkmanager" ];
    initialPassword = "minos";
  };
  security.sudo.wheelNeedsPassword = false;

  # Seed a simulated /uxp fabric tree on boot so cosmic-applet-uxp & uxp-mcp-bridge have live peers
  systemd.tmpfiles.rules = [
    "d /uxp 0755 minos users -"
    "d /uxp/dev 0755 minos users -"
    "d /uxp/dev/local/sys 0755 minos users -"
    "d /uxp/dev/builder/ipc/proc 0755 minos users -"
    "d /uxp/dev/builder/fs/os 0755 minos users -"
    "d /uxp/dev/watch/sys 0755 minos users -"
    "d /uxp/dev/phone/ipc/telephony 0755 minos users -"
    "f /uxp/dev/local/sys/os_generation 0644 minos users - 42"
    "f /uxp/dev/builder/fs/os/current 0644 minos users - 43"
    "f /uxp/dev/watch/sys/battery 0644 minos users - 91%"
    "f /uxp/dev/builder/ipc/proc/minos-build 0644 minos users - running (82%)"
  ];

  environment.systemPackages = with pkgs; [
    self.packages.${system}.uxp-mcp-bridge
    self.packages.${system}.minos-launcher
    self.packages.${system}.cosmic-applet-uxp
    jq
  ];

  system.stateVersion = "26.05";
}
