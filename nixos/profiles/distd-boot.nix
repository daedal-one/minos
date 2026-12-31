# Bootable NixOS profile for MinOS transported over authenticated `distd` QUIC -> Snix virtiofs.
# Matches the `distd-snix` boot contract (`kernel`, `initrd`, `system`, `boot.json`) so it can
# be exported with `distd-snix/scripts/export-closure.py` and booted in QEMU (no KVM required).
{ self }:
{ lib, pkgs, modulesPath, ... }:
let
  system = pkgs.stdenv.hostPlatform.system;
in
{
  imports = [
    (modulesPath + "/profiles/minimal.nix")
    self.nixosModules.default
  ];

  networking.hostName = "minos-distd-vm";
  networking.useDHCP = false;
  boot.loader.grub.enable = false;
  boot.initrd.availableKernelModules = [ "virtio_pci" "virtio_mmio" "virtiofs" ];
  boot.kernelParams = [
    "console=${if pkgs.stdenv.hostPlatform.isAarch64 then "ttyAMA0" else "ttyS0"}"
    "panic=1"
  ];

  fileSystems."/" = {
    device = "none";
    fsType = "tmpfs";
    options = [ "mode=0755" ];
    neededForBoot = true;
  };
  fileSystems."/nix/store" = {
    device = "snix";
    fsType = "virtiofs";
    options = [ "ro" ];
    neededForBoot = true;
  };
  boot.initrd.systemd.tmpfiles.settings."10-snix-root"."/sysroot/etc/os-release".f = {
    mode = "0644";
    argument = "ID=minos";
  };

  # Enable MinOS UXP + binaries (keep COSMIC graphical greeter optional for headless TCG proof)
  minos.uxp.enable = true;
  environment.systemPackages = [
    self.packages.${system}.uxp-mcp-bridge
    self.packages.${system}.minos-launcher
    self.packages.${system}.cosmic-applet-uxp
  ];

  nix.enable = false;
  security.sudo.enable = false;
  users.mutableUsers = false;
  users.allowNoPasswordLogin = true;
  documentation.enable = false;
  documentation.nixos.enable = false;
  i18n.supportedLocales = [ "en_US.UTF-8/UTF-8" ];
  system.stateVersion = "26.05";

  # Stage-2 proof: verify /nix/store came from distd -> Snix virtiofs AND exercise uxp-mcp-bridge
  systemd.services.minos-distd-boot-proof = {
    description = "Verify MinOS booted from distd -> Snix virtiofs and exercise uxp-mcp-bridge";
    wantedBy = [ "multi-user.target" ];
    after = [ "local-fs.target" ];
    serviceConfig = {
      Type = "oneshot";
      StandardOutput = "journal+console";
      StandardError = "journal+console";
    };
    script = ''
      set -eux
      ${pkgs.util-linux}/bin/findmnt --direction backward --first-only -rn -o FSTYPE,SOURCE,OPTIONS /nix/store
      test "$(${pkgs.util-linux}/bin/findmnt --direction backward --first-only -rn -o FSTYPE /nix/store)" = virtiofs
      test "$(${pkgs.util-linux}/bin/findmnt --direction backward --first-only -rn -o SOURCE /nix/store)" = snix
      test -L /run/current-system

      # Verify all three MinOS binaries exist in the transported system profile
      test -x /run/current-system/sw/bin/uxp-mcp-bridge
      test -x /run/current-system/sw/bin/minos-launcher
      test -x /run/current-system/sw/bin/cosmic-applet-uxp

      # Exercise live MCP JSON-RPC over a simulated /uxp fabric tree
      ${pkgs.coreutils}/bin/mkdir -p /tmp/uxp/dev/builder/ipc/proc /tmp/uxp/dev/watch/sys
      echo '{"level":92}' > /tmp/uxp/dev/watch/sys/battery.json
      echo '{"id":"minos-build"}' > /tmp/uxp/dev/builder/ipc/proc/minos-build.json

      printf '%s\n%s\n%s\n' \
        '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
        '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fabric.proc.list","arguments":{"_minos":{"peer":"builder"}}}}' \
      | UXP_ROOT=/tmp/uxp MINOS_DEV_LEASE=1 /run/current-system/sw/bin/uxp-mcp-bridge \
      | ${pkgs.coreutils}/bin/tee /tmp/mcp-out.jsonl

      ${pkgs.gnugrep}/bin/grep -q '"name":"fabric.proc.list"' /tmp/mcp-out.jsonl
      ${pkgs.gnugrep}/bin/grep -q 'minos-build' /tmp/mcp-out.jsonl

      ${pkgs.hello}/bin/hello
      echo MINOS_DISTD_BOOT_OK
      echo DISTD_SNIX_BOOT_OK
      ${pkgs.systemd}/bin/systemctl --no-block poweroff
    '';
  };
}
