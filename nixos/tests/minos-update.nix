# Install onto a disk, encrypted boot, signed update, blessing, fallback from a failed update.
#
# `installer` runs the real `minos-install` onto an empty disk; `target` then boots that disk with
# UEFI, systemd-boot and the published UKIs. The system is the bare-metal profile without the
# desktop, so it builds and boots in minutes.
#
# secureBoot = false: firmware without Secure Boot, so the TPM (swtpm) must be refused and every
#   boot after the first is unlocked by typing the recovery key on the keyboard.
# secureBoot = true: firmware in Setup Mode. systemd-boot enrols the machine's own keys, the disk
#   is sealed to the TPM, and every later boot (updates included) unlocks by itself.
{
  pkgs,
  self,
  secureBoot ? false,
}:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;
  uxpBoot = self.packages.${system}.uxp-boot;

  # The bare-metal module installs the first-boot GUI; this test neither runs nor builds it.
  selfStub = self // {
    packages = self.packages // {
      ${system} = self.packages.${system} // {
        minos-launcher = pkgs.writeShellScriptBin "minos-launcher" "exit 0";
      };
    };
    nixosModules = self.nixosModules // {
      default = import ../modules {
        self = selfStub;
        craftInputs = { };
      };
    };
  };

  installedSystem =
    generation:
    import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit system;
      modules = [
        (import ../profiles/bare-metal.nix { self = selfStub; })
        (pkgs.path + "/nixos/modules/testing/test-instrumentation.nix")
        {
          minos.cosmic.enable = false;
          minos.craftApps.enable = false;
          minos.agentShell.enable = false;
          minos.appStore.enable = false;
          minos.browser.enable = false;
          minos.uxp.enable = false;
          minos.uxp.fabric.enable = false;
          minos.uxp.voice.enable = false;
          hardware.enableRedistributableFirmware = false;
          hardware.graphics.enable = false;
          hardware.bluetooth.enable = false;
          services.pipewire.enable = false;
          services.upower.enable = false;
          services.power-profiles-daemon.enable = false;

          # QEMU's disks and console.
          boot.initrd.availableKernelModules = [
            "virtio_pci"
            "virtio_blk"
            "virtio_console"
          ];

          # Test instrumentation gives root an empty password for its console.
          users.users.root.hashedPasswordFile = lib.mkForce null;

          environment.systemPackages = [ pkgs.jq ];
          environment.etc."minos-test-generation".text = "${toString generation}\n";
        }
        # Generation 3 is a bad update: it boots, but never reaches boot-complete.target.
        (lib.mkIf (generation == 3) {
          systemd.services.minos-test-broken = {
            requiredBy = [ "boot-complete.target" ];
            before = [ "boot-complete.target" ];
            serviceConfig.Type = "oneshot";
            script = "exit 1";
          };
        })
      ];
    };

  release =
    generation:
    import ../lib/release-builder.nix {
      inherit pkgs lib uxpBoot generation;
      bareMetalConfig = (installedSystem generation).config;
      keepBlobs = false;
    };
  releases = lib.genAttrs [ "1" "2" "3" ] (n: release (lib.toInt n));

  # One disk holding the repository as it looked after each publish, plus tampered copies of the
  # second. The publisher seed is generated here and never leaves the build directory.
  repoImage =
    pkgs.runCommand "minos-update-test-repo"
      {
        nativeBuildInputs = [
          uxpBoot
          pkgs.squashfsTools
          pkgs.jq
        ];
      }
      ''
        uxp-boot keygen --out "$TMPDIR/keys" >/dev/null
        mkdir -p "$TMPDIR/repo" "$TMPDIR/image"
        publish() {
          uxp-boot publish --repo "$TMPDIR/repo" --store-root /nix/store \
            --paths-file "$1" --uki "$2" --rescue-uki "$3" --gen "$4" \
            --channel stable --arch ${system} --seed "$TMPDIR/keys/publisher.seed"
          cp -a "$TMPDIR/repo" "$TMPDIR/image/g$4"
        }
        ${lib.concatMapStrings (
          n:
          let
            r = releases.${n};
          in
          ''
            publish ${r.closure}/store-paths ${r.uki} ${r.rescueUki} ${n}
          ''
        ) [ "1" "2" "3" ]}
        cp ${releases."1".systemdBootEfi} "$TMPDIR/image/g1/ukis/systemd-boot${releases."1".efiArch}.efi"

        cp -a "$TMPDIR/image/g2" "$TMPDIR/image/bad-uki"
        chmod u+w "$TMPDIR/image/bad-uki/ukis/minos-gen2.efi"
        echo tampered >> "$TMPDIR/image/bad-uki/ukis/minos-gen2.efi"

        cp -a "$TMPDIR/image/g2" "$TMPDIR/image/bad-signature"
        head="$TMPDIR/image/bad-signature/channels/${system}/stable.json"
        jq '.latest_generation = 4 | .release.statement.generation = 4' "$head" > head.json
        cp head.json "$head"

        mkdir -p "$out"
        mksquashfs "$TMPDIR/image" "$out/repo.img" -all-root -comp zstd -processors "$NIX_BUILD_CORES" -no-progress
      '';

  minosInstall =
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit system;
      modules = [
        (import ../profiles/installer.nix {
          self = selfStub;
          releaseArtifacts = releases."1";
        })
      ];
    }).config.system.build.minosInstall;

  firmware = if secureBoot then pkgs.OVMFFull else pkgs.OVMF;
in
pkgs.testers.nixosTest {
  name = "minos-update" + lib.optionalString secureBoot "-secureboot";

  nodes.installer = {
    virtualisation = {
      useEFIBoot = true;
      efi.OVMF = firmware;
      tpm.enable = true;
      memorySize = 3072;
      cores = 4;
      emptyDiskImages = [ 8192 ];
    };
    boot.supportedFilesystems = [
      "vfat"
      "xfs"
      "squashfs"
    ];
    boot.kernelModules = [ "dm_crypt" ];
    environment.systemPackages = [ minosInstall ];
  };

  # Boots whatever is on the disk `installer` wrote; this node's own NixOS config is unused.
  nodes.target = {
    virtualisation = {
      useEFIBoot = true;
      efi.OVMF = firmware;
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

  testScript = ''
    import json
    import os
    import re

    SECURE_BOOT = ${if secureBoot then "True" else "False"}
    STATE = "/var/lib/uxp"
    DEVICE = "/dev/disk/by-partlabel/MINOS-STATE"
    ESP = "/boot/EFI/Linux"


    def watermark():
        return json.loads(target.succeed("cat /mnt/state/cache/uxp/db/watermark.json"))


    def boot(generation, first=False):
        # On the first Secure Boot start systemd-boot enrols the keys and resets the machine.
        target.start(allow_reboot=first and SECURE_BOOT)
        if not first and not SECURE_BOOT:
            target.wait_for_console_text("Please enter passphrase for disk", timeout=600)
            target.send_chars(recovery_key + "\n")
        target.wait_for_unit("multi-user.target")
        # Returns once no boot job is pending, so blessing has had its chance to run.
        target.execute("systemctl is-system-running --wait")
        target.succeed(f"grep -qw minos.gen={generation} /proc/cmdline")
        target.succeed(f"grep -qx {generation} /etc/minos-test-generation")
        target.succeed("mkdir -p /run/repo && mount -o ro /dev/disk/by-id/virtio-repo /run/repo")


    def assert_blessed(generation):
        assert watermark()["blessed_generation"] == generation, watermark()
        target.succeed(f"test -e {ESP}/minos-gen{generation}.efi")
        target.fail(f"ls {ESP}/minos-gen{generation}+*")


    with subtest("minos-install installs generation 1 non-interactively"):
        installer.wait_for_unit("multi-user.target")
        installer.succeed("test -e /dev/tpmrm0 && test -d /sys/firmware/efi/efivars")
        installer.succeed("mkdir -p /run/repo && mount -o loop,ro ${repoImage}/repo.img /run/repo")
        output = installer.succeed("minos-install --yes --disk /dev/vdb --repo /run/repo/g1 2>&1")
        found = re.search(r"(?:[a-z0-9]{8}-){7}[a-z0-9]{8}", output)
        assert found, "installer printed no recovery key"
        recovery_key = found.group(0)
        installer.succeed("mount -o ro /dev/vdb1 /mnt")
        firstboot_key = installer.succeed("cat /mnt/EFI/Linux/.firstboot-tpm2.key").strip()
        assert firstboot_key
        installer.succeed("umount /mnt && sync")
        installer.shutdown()

    os.environ["NIX_DISK_IMAGE"] = str(installer.state_dir / "empty0.qcow2")

    with subtest("first boot: encrypted state, verified store, blessed"):
        boot(1, first=True)
        target.succeed("cryptsetup isLuks /dev/disk/by-partlabel/MINOS-STATE")
        target.succeed("findmnt -no SOURCE /mnt/state | grep -qx /dev/mapper/state")
        target.succeed("findmnt -no FSTYPE /nix/store | grep -qx overlay")
        target.succeed("grep -q ' /run/uxp/cas fuse' /proc/mounts")
        target.succeed("pgrep -f '^@uxp-casd'")
        assert_blessed(1)

    with subtest("the first-boot key is retired and the recovery key opens the disk"):
        target.succeed("test -e /dev/tpmrm0")
        target.succeed(f"test ! -e {ESP}/.firstboot-tpm2.key")
        target.succeed(f"printf %s '{recovery_key}' | cryptsetup open --test-passphrase --key-file=- {DEVICE}")
        target.fail(f"printf %s '{firstboot_key}' | cryptsetup open --test-passphrase --key-file=- {DEVICE}")

    if SECURE_BOOT:
        with subtest("Secure Boot enforces the machine's keys and the TPM is sealed"):
            target.succeed("bootctl status 2>/dev/null | grep -q 'Secure Boot: enabled'")
            target.succeed(f"cryptsetup luksDump {DEVICE} | grep -q systemd-tpm2")
    else:
        with subtest("without Secure Boot the TPM is refused"):
            target.succeed("journalctl -b -u minos-tpm2-firstboot-seal | grep -q 'TPM auto-unlock NOT set up'")
            target.fail(f"cryptsetup luksDump {DEVICE} | grep -q systemd-tpm2")
            target.fail("minos-reseal-tpm2 </dev/null")
            target.fail(f"cryptsetup luksDump {DEVICE} | grep -q systemd-tpm2")

    with subtest("tampered releases are refused"):
        target.succeed(f"echo from-gen1 > {STATE}/state-file")
        for repo in ["bad-uki", "bad-signature"]:
            target.fail(f"minos-updater pull --source /run/repo/{repo}")
            target.fail(f"ls {ESP} | grep -E 'minos-gen[24]'")
            assert watermark()["watermark"] == 1, watermark()

    with subtest("signed update to generation 2 is staged, booted and blessed"):
        target.succeed("minos-updater pull --source /run/repo/g2")
        target.succeed(f"test -e {ESP}/minos-gen2+3.efi")
        target.shutdown()
        boot(2)
        assert_blessed(2)
        target.succeed(f"grep -qx from-gen1 {STATE}/state-file")

    with subtest("older generations are refused"):
        out = target.succeed("minos-updater pull --source /run/repo/g1")
        assert "up-to-date" in out, out
        target.fail(
            "uxp-boot stage-update --release /run/repo/g1/releases/gen-1.json "
            "--uki /run/repo/g1/ukis/minos-gen1.efi "
            "--pubkey /mnt/state/persist/current/etc/minos/publisher.pub"
        )
        assert watermark()["watermark"] == 2, watermark()

    with subtest("a failing generation 3 is never blessed"):
        target.succeed("minos-updater pull --source /run/repo/g3")
        target.succeed(f"echo after-staging > {STATE}/after-staging")
        target.shutdown()
        for attempt in [1, 2, 3]:
            boot(3)
            target.succeed("systemctl is-failed minos-test-broken.service")
            assert watermark()["blessed_generation"] == 2, watermark()
            target.succeed(f"ls {ESP} | grep -qx 'minos-gen3+{3 - attempt}-{attempt}.efi'")
            if attempt == 1:
                target.succeed(f"echo from-gen3 > {STATE}/state-file")
                target.succeed(f"echo from-gen3 > {STATE}/gen3-only")
            else:
                # The failed generation keeps its own state between its attempts.
                target.succeed(f"grep -qx from-gen3 {STATE}/gen3-only")
            target.shutdown()

    with subtest("boot counting falls back to generation 2 and restores its state"):
        boot(2)
        assert_blessed(2)
        target.succeed(f"grep -qx from-gen1 {STATE}/state-file")
        target.succeed(f"grep -qx after-staging {STATE}/after-staging")
        target.succeed(f"test ! -e {STATE}/gen3-only")
        target.succeed("grep -qx from-gen3 /mnt/state/persist/failed-3/var/lib/uxp/gen3-only")

    with subtest("state written after the rollback survives two reboots"):
        target.succeed(f"echo after-rollback > {STATE}/after-rollback")
        for _ in range(2):
            target.shutdown()
            boot(2)
            target.succeed(f"grep -qx after-rollback {STATE}/after-rollback")
        target.succeed("ls -d /mnt/state/persist/failed-* | grep -qx /mnt/state/persist/failed-3")
        # The failed release stays refused; it must not be staged again.
        out = target.succeed("minos-updater pull --source /run/repo/g3")
        assert "up-to-date" in out, out
  '';
}
