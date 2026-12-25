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
  # QEMU fw_cfg carries the clipboard session token from the macOS runner.
  boot.initrd.kernelModules = [ "qemu_fw_cfg" ];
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
  minos.bootSplash.enable = lib.mkDefault true;
  minos.cosmic.enable = true;
  # No Qt/GTK/Python anywhere in the image (see the option for what that turns off).
  minos.cosmic.pureRust = true;
  minos.uxp.enable = true;
  minos.uxp.fabric = {
    enable = true;
    agentPackage = self.packages.${system}.uxp-agent;
    fsdPackage = self.packages.${system}.uxp-fsd;
    rdsPackage = self.packages.${system}.uxp-rds;
  };
  # Host <-> VM clipboard over UXP ipc/clip/current (start `uxp-clipd host` on macOS;
  # scripts/run-desktop-vm.sh does it and passes the token via fw_cfg).
  minos.uxp.clipboard.enable = true;
  # Build the COSMIC-themed ArtCraft forks (daedal-one/*/cosmic-minos) pinned in flake.nix.
  minos.craftApps.enable = lib.mkDefault true;
  minos.craftApps.source = lib.mkDefault "flake-pinned";
  minos.craftApps.apps = lib.mkDefault [
    "pdfcraft"
    "vectorcraft"
    "photocraft"
    "wordcraft"
  ];

  # AgentShell as a second session next to COSMIC, app store and browser. No persistence here:
  # Flatpak installs last until the VM shuts down.
  minos.agentShell.enable = lib.mkDefault true;
  minos.appStore.enable = lib.mkDefault true;
  minos.browser.enable = lib.mkDefault true;

  # Hardware-independent Wayland/Mesa flags for virtio-gpu inside QEMU (HVF & KVM).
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

  # QEMU virt has no ACPI/DMI or switchable graphics; system76-power exits with os error 2.
  hardware.system76.power-daemon.enable = lib.mkForce false;

  # Never auto-suspend inside a QEMU VM (ACPI sleep blanks virtio-gpu scanout over VNC/SPICE).
  systemd.targets.sleep.enable = false;
  systemd.targets.suspend.enable = false;
  systemd.targets.hibernate.enable = false;
  systemd.targets.hybrid-sleep.enable = false;

  # SPICE guest agent for auto-resize + clipboard when running under remote KVM SPICE
  # (harmless no-op when booted locally on Apple Silicon HVF without a SPICE channel).
  services.spice-vdagentd.enable = true;

  environment.systemPackages = with pkgs; [
    self.packages.${system}.uxp-mcp-bridge
    self.packages.${system}.minos-launcher
    self.packages.${system}.cosmic-applet-uxp
    self.packages.${system}.uxp-clipd
    jq
  ];

  system.stateVersion = "26.05";
}
