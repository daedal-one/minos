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
  minos.cosmic.enable = true;
  # No Qt/GTK/Python anywhere in the image (see the option for what that turns off).
  minos.cosmic.pureRust = true;
  minos.uxp.enable = true;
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

  # Hardware-independent Wayland/Mesa flags:
  # - aarch64 Apple Silicon HVF has no virgl, so force llvmpipe software GL.
  # - x86_64 KVM on dsh-dev uses virtio-gpu-gl-pci (virgl) backed by the host RDNA2 GPU.
  environment.sessionVariables = {
    WLR_NO_HARDWARE_CURSORS = "1";
    COSMIC_DATA_CONTROL_ENABLED = "1";
  } // lib.optionalAttrs pkgs.stdenv.hostPlatform.isAarch64 {
    LIBGL_ALWAYS_SOFTWARE = "1";
  };

  hardware.graphics.enable = true;

  # Sunshine game/desktop streaming server on x86_64 KVM (connect with Moonlight over Tailscale UDP).
  services.sunshine = lib.mkIf pkgs.stdenv.hostPlatform.isx86_64 {
    enable = true;
    autoStart = true;
    capSysAdmin = true;
    openFirewall = true;
    settings = {
      encoder = "software";
      origin_web_ui_allowed = "wan";
      csrf_allowed_origins = "https://100.94.63.54:47990,https://localhost:47990,https://127.0.0.1:47990";
    };
  };

  users.users.minos = {
    isNormalUser = true;
    description = "MinOS User";
    extraGroups = [ "wheel" "video" "audio" "input" "uinput" "networkmanager" ];
    initialPassword = "minos";
  };
  security.sudo.wheelNeedsPassword = false;

  # QEMU virt has no ACPI/DMI or switchable graphics; system76-power exits with os error 2.
  hardware.system76.power-daemon.enable = lib.mkForce false;

  # SPICE guest agent for auto-resize + clipboard when running under remote KVM SPICE
  # (harmless no-op when booted locally on Apple Silicon HVF without a SPICE channel).
  services.spice-vdagentd.enable = true;

  # Seed a simulated /uxp fabric tree on boot so cosmic-applet-uxp & uxp-mcp-bridge have live peers.
  # Every parent directory is listed explicitly so systemd-tmpfiles never creates root-owned
  # intermediate dirs under minos-owned /uxp (which triggers "unsafe path transition").
  systemd.tmpfiles.rules = [
    "d /uxp 0755 minos users -"
    "d /uxp/home 0755 minos users -"
    "d /uxp/home/pim 0755 minos users -"
    "d /uxp/dev 0755 minos users -"
    "d /uxp/dev/local 0755 minos users -"
    "d /uxp/dev/local/sys 0755 minos users -"
    "d /uxp/dev/local/ipc 0755 minos users -"
    "d /uxp/dev/local/ipc/clip 0755 minos users -"
    "d /uxp/dev/builder 0755 minos users -"
    "d /uxp/dev/builder/ipc 0755 minos users -"
    "d /uxp/dev/builder/ipc/proc 0755 minos users -"
    "d /uxp/dev/builder/fs 0755 minos users -"
    "d /uxp/dev/builder/fs/os 0755 minos users -"
    "d /uxp/dev/watch 0755 minos users -"
    "d /uxp/dev/watch/sys 0755 minos users -"
    "d /uxp/dev/phone 0755 minos users -"
    "d /uxp/dev/phone/ipc 0755 minos users -"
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
    self.packages.${system}.uxp-clipd
    jq
  ];

  system.stateVersion = "26.05";
}
