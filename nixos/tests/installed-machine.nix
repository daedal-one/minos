# A real MinOS installation for VM tests: the bare-metal profile without the desktop, published as
# signed releases, installed by `minos-install` and booted through UEFI, Secure Boot and the TPM.
#
# The firmware starts in Setup Mode, so the first boot resets once (`allow_reboot`).
{
  pkgs,
  self,
  withKeyService ? false,
  # Modules for every generation, before those of the test.
  modules ? [ ],
}:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;
  uxpBoot = self.packages.${system}.uxp-boot;

  # The bare-metal module installs the first-boot GUI; the tests neither run nor build it.
  selfStub = self // {
    packages = self.packages // {
      ${system} = self.packages.${system} // {
        minos-launcher = pkgs.writeShellScriptBin "minos-launcher" "sleep infinity";
        uxp-agent = null;
      };
    };
    nixosModules = self.nixosModules // {
      default = import ../modules {
        self = selfStub;
        craftInputs = { };
      };
    };
  };

  # A compositor as far as the health check can tell: it listens on a Wayland socket.
  compositor = "${pkgs.systemd}/bin/systemd-socket-activate -l \"$XDG_RUNTIME_DIR/wayland-0\" ${pkgs.coreutils}/bin/sleep infinity";

  installedSystem =
    testModules:
    import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit system;
      modules = [
        (import ../profiles/bare-metal.nix { self = selfStub; })
        (pkgs.path + "/nixos/modules/testing/test-instrumentation.nix")
      ]
      ++ modules
      ++ [
        {
          minos.cosmic.enable = false;
          minos.approvalScreen.enable = withKeyService;
          minos.keyService.enable = withKeyService;
          minos.craftApps.enable = false;
          minos.agentShell.enable = false;
          minos.appStore.enable = false;
          minos.browser.enable = false;
          minos.uxp.enable = false;
          minos.uxp.fabric.enable = false;
          minos.uxp.voice.enable = false;
          hardware.enableRedistributableFirmware = false;
          hardware.graphics.enable = false;
          minos.bootSplash.enable = false;
          hardware.bluetooth.enable = false;
          services.pipewire.enable = false;
          services.upower.enable = false;
          services.power-profiles-daemon.enable = false;
          # greetd brings these; they would only make every release bigger.
          services.graphical-desktop.enable = lib.mkForce false;
          services.speechd.enable = lib.mkForce false;

          # QEMU's disks and console.
          boot.initrd.availableKernelModules = [
            "virtio_pci"
            "virtio_blk"
            "virtio_console"
          ];

          # Test instrumentation gives root an empty password for its console.
          users.users.root.hashedPasswordFile = lib.mkForce null;

          environment.systemPackages = [
            pkgs.jq
            pkgs.socat
            pkgs.acl
          ];

          # Stand-ins for the greeter and for the first-boot GUI's compositor (no COSMIC here).
          services.greetd.enable = true;
          services.greetd.settings.default_session.command = lib.mkDefault "${pkgs.writeShellScript "minos-test-greeter" "exec ${compositor}"}";
          nixpkgs.overlays = [
            (_: _: {
              cosmic-comp = pkgs.writeShellScriptBin "cosmic-comp" "exec ${compositor}";
            })
          ];
          minos.bareMetal.bootHealthTimeoutSec = 90;
        }
      ]
      ++ testModules;
    };
in
{
  inherit compositor uxpBoot;

  release =
    generation: testModules:
    let
      inherit (installedSystem testModules) config;
    in
    import ../lib/release-builder.nix {
      inherit pkgs lib uxpBoot generation;
      # Test instrumentation makes the kernel panic on an initrd failure; boot as shipped instead.
      bareMetalConfig = config // {
        boot = config.boot // {
          kernelParams = lib.filter (
            p: p != "panic=1" && p != "boot.panic_on_fail"
          ) config.boot.kernelParams;
        };
      };
      keepBlobs = false;
    };

  minosInstall =
    releaseArtifacts:
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit system;
      modules = [
        (import ../profiles/installer.nix {
          self = selfStub;
          inherit releaseArtifacts;
        })
      ];
    }).config.system.build.minosInstall;

  firmware = pkgs.OVMFFull;

  # Runs `minos-install` onto its second disk, /dev/vdb.
  installer = { ovmf, minosInstall, diskSize ? 8192 }: {
    virtualisation = {
      useEFIBoot = true;
      efi.OVMF = ovmf;
      tpm.enable = true;
      memorySize = 3072;
      cores = 4;
      emptyDiskImages = [ diskSize ];
    };
    boot.supportedFilesystems = [
      "vfat"
      "xfs"
      "squashfs"
    ];
    boot.kernelModules = [ "dm_crypt" ];
    environment.systemPackages = [ minosInstall ];
  };

  # Boots whatever is on the disk `installer` wrote; the node's own NixOS config is unused.
  # The repository is the disk with the serial `repo`.
  installed = { ovmf, repoImage }: {
    virtualisation = {
      useEFIBoot = true;
      efi.OVMF = ovmf;
      directBoot.enable = false;
      useDefaultFilesystems = false;
      mountHostNixStore = false;
      fileSystems."/" = {
        device = "none";
        fsType = "tmpfs";
      };
      tpm.enable = true;
      memorySize = 3072;
      cores = 4;
      qemu.drives = [
        {
          name = "repo";
          file = "${repoImage}/repo.img";
          driveExtraOpts = {
            format = "raw";
            readonly = "on";
          };
          deviceExtraOpts.serial = "repo";
        }
      ];
    };
  };
}
