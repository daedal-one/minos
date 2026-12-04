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
  minos.cosmic.enable = true;
  minos.uxp.enable = true;
  # Toggle to true when building with Craft apps included (adds Rust build time on first build)
  minos.craftApps.enable = lib.mkDefault false;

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
