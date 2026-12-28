# Install onto a disk, encrypted boot, signed update, blessing, fallback from a failed update.
#
# `installer` runs the real `minos-install` onto an empty disk; `target` then boots that disk with
# UEFI, systemd-boot and the published UKIs. The system is the bare-metal profile without the
# desktop, so it builds and boots in minutes.
#
# The firmware starts in Setup Mode. systemd-boot enrols the machine's own keys, the disk is sealed
# to the TPM, and every later boot (updates included) unlocks by itself. MinOS needs a TPM 2.0 and
# Secure Boot, so without them the installer must leave the disk alone and an installed system must
# stop before unlocking it.
{
  pkgs,
  self,
  selinux ? "permissive",
}:
let
  inherit (pkgs) lib;
  # Public CI has no UXP source, and tests everything but the key service.
  withKeyService = builtins.pathExists "${self.inputs.uxp}/uxp-fabric-node/crates/keyd";
  trial = import ./selinux-trial.nix { inherit lib pkgs; mode = selinux; };
  system = pkgs.stdenv.hostPlatform.system;
  uxpBoot = self.packages.${system}.uxp-boot;

  # The bare-metal module installs the first-boot GUI; this test neither runs nor builds it.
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
  # From generation 3 on the greeter's compositor dies a few seconds after it came up.
  greeter =
    generation:
    pkgs.writeShellScript "minos-test-greeter" (
      if generation >= 3 then
        ''
          ${compositor} &
          sleep 8
          kill $!
          exit 1
        ''
      else
        ''
          [ ! -e /run/minos-test-break-greeter ] || exit 1
          exec ${compositor}
        ''
    );

  installedSystem =
    generation:
    import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit system;
      modules = [
        (import ../profiles/bare-metal.nix { self = selfStub; })
        (pkgs.path + "/nixos/modules/testing/test-instrumentation.nix")
        trial.module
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
          environment.etc."minos-test-generation".text = "${toString generation}\n";

          # Stand-ins for the greeter and for the first-boot GUI's compositor (no COSMIC here).
          services.greetd.enable = true;
          services.greetd.settings.default_session.command = "${greeter generation}";
          nixpkgs.overlays = [
            (_: _: {
              cosmic-comp = pkgs.writeShellScriptBin "cosmic-comp" "exec ${compositor}";
            })
          ];
          minos.bareMetal.bootHealthTimeoutSec = 90;
        }
        # Generations 3 and 4 are bad updates: the greeter crash-loops.
        (lib.mkIf (generation >= 3) {
          systemd.services.greetd = {
            startLimitIntervalSec = 0;
            serviceConfig = {
              Restart = lib.mkForce "always";
              RestartSec = 1;
            };
          };
        })
        # Generation 3 writes state, and its second boot never reaches a verdict.
        (lib.mkIf (generation == 3) {
          systemd.services.minos-test-attempts = {
            requiredBy = [ "boot-complete.target" ];
            before = [
              "minos-boot-check.service"
              "boot-complete.target"
            ];
            serviceConfig.Type = "oneshot";
            script = ''
              cd /var/lib/uxp
              echo from-gen3 > state-file
              echo attempt >> gen3-only
              sync
              [ "$(wc -l < gen3-only)" != 2 ] || exec sleep infinity
            '';
          };
        })
        # Generation 4 additionally fails in the initrd the first time.
        (lib.mkIf (generation == 4) {
          boot.initrd.systemd.services.uxp-boot.serviceConfig.ExecStartPre =
            "/bin/sh -c 'test -e /sysroot/mnt/state/initrd-failed-once || { touch /sysroot/mnt/state/initrd-failed-once; sync; exit 1; }'";
        })
      ];
    };

  release =
    generation:
    let
      inherit (installedSystem generation) config;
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
  releases = lib.genAttrs [ "1" "2" "3" "4" ] (n: release (lib.toInt n));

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
          # Hard links: publishing replaces files by renaming, and tampering below copies first.
          cp -al "$TMPDIR/repo" "$TMPDIR/image/g$4"
        }
        ${lib.concatMapStrings (
          n:
          let
            r = releases.${n};
          in
          ''
            publish ${r.closure}/store-paths ${r.uki} ${r.rescueUki} ${n}
          ''
        ) [ "1" "2" "3" "4" ]}
        cp ${releases."1".systemdBootEfi} "$TMPDIR/image/g1/ukis/systemd-boot${releases."1".efiArch}.efi"

        cp -al "$TMPDIR/image/g2" "$TMPDIR/image/bad-uki"
        cp --remove-destination "$TMPDIR/image/g2/ukis/minos-gen2.efi" "$TMPDIR/image/bad-uki/ukis/"
        chmod u+w "$TMPDIR/image/bad-uki/ukis/minos-gen2.efi"
        echo tampered >> "$TMPDIR/image/bad-uki/ukis/minos-gen2.efi"
        # Intact patches would rebuild the genuine UKI without reading the tampered one.
        find "$TMPDIR/image/bad-uki/patches" -type f | while read -r patch; do
          rm "$patch"
          echo tampered > "$patch"
        done

        cp -al "$TMPDIR/image/g2" "$TMPDIR/image/bad-signature"
        head="$TMPDIR/image/bad-signature/channels/${system}/stable.json"
        jq '.latest_generation = 4 | .release.statement.generation = 4' "$head" > head.json
        rm "$head"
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

  firmware = pkgs.OVMFFull;
  # The default one supports Secure Boot too, and starts in Setup Mode.
  firmwareWithoutSecureBoot = pkgs.OVMF.override { secureBoot = false; };
  # Boots whatever is on the disk `installer` wrote; the node's own NixOS config is unused.
  installed = ovmf: {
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

  # A computer that cannot run MinOS.
  unsupported = virtualisation: {
    virtualisation = {
      useEFIBoot = true;
      emptyDiskImages = [ 64 ];
    } // virtualisation;
    environment.systemPackages = [ minosInstall ];
  };
in
pkgs.testers.nixosTest {
  name = "minos-update" + trial.suffix;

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

  nodes.noTpm = unsupported { efi.OVMF = firmware; };
  nodes.noSecureBoot = unsupported {
    efi.OVMF = firmwareWithoutSecureBoot;
    tpm.enable = true;
  };

  nodes.insecure = installed firmwareWithoutSecureBoot;
  nodes.target = installed firmware;

  testScript = ''
    import json
    import os
    import re
    import select

    STATE = "/var/lib/uxp"
    DEVICE = "/dev/disk/by-partlabel/MINOS-STATE"
    ESP = "/boot/EFI/Linux"


    def watermark():
        return json.loads(target.succeed("cat /mnt/state/cache/uxp/db/watermark.json"))


    def boot(generation, first=False):
        # On the first Secure Boot start systemd-boot enrols the keys and resets the machine.
        target.start(allow_reboot=first)
        check_booted(generation)


    def check_booted(generation):
        target.wait_for_unit("multi-user.target")
        # Returns once no boot job is pending, so blessing has had its chance to run.
        target.execute("systemctl is-system-running --wait")
        target.succeed(f"grep -qw minos.gen={generation} /proc/cmdline")
        target.succeed(f"grep -qx {generation} /etc/minos-test-generation")
        target.succeed("mkdir -p /run/repo && mount -o ro /dev/disk/by-id/virtio-repo /run/repo")
        assert_sandboxes_set_up()


    def assert_sandboxes_set_up():
        # A unit whose sandbox cannot be set up, or that was dropped to break an ordering cycle.
        target.fail("journalctl -b | grep -E 'ordering cycle|status=(218/CAPABILITIES|226/NAMESPACE|228/SECCOMP)'")


    def device_key():
        """Logs in to the key service as some user would, and returns the public key it unlocks."""
        requests = '{"operation":"login","secret":"' + "A" * 43 + '="}\\n{"operation":"status"}\\n'
        target.wait_for_file("/run/uxp-key/key.sock")
        out = target.succeed(
            f"(printf '{requests}'; sleep 5) | setpriv --reuid 1500 --regid 100 --clear-groups "
            "socat - UNIX-CONNECT:/run/uxp-key/key.sock"
        ).splitlines()
        assert json.loads(out[0]) == {"ok": True}, out[0]
        status = json.loads(out[1])
        assert status["unlocked"], status
        return status["device_key"]


    def pull(repo):
        # Through the service, so that the pull and its checkpoint happen inside its sandbox.
        target.succeed(f"mkdir -p /etc/minos && echo /run/repo/{repo} > /etc/minos/update-sources.conf")
        target.succeed("systemctl start minos-updater.service")
        target.succeed("rm /etc/minos/update-sources.conf")


    def reconnect():
        # The guest rebooted by itself: drop what earlier boots sent on the root shell's socket.
        shell = target.shell
        assert shell
        while select.select([shell], [], [], 0)[0]:
            shell.recv(4096)
        target.connected = False
        target.connect()


    def wait_for_reboot(message):
        target.wait_for_console_text(f"minos-boot: {message}.*; rebooting", timeout=900)


    def verdict(generation):
        return target.succeed(f"cat /mnt/state/boot-failures/generation-{generation}.log")


    def assert_blessed(generation):
        assert watermark()["blessed_generation"] == generation, watermark()
        target.succeed(f"test -e {ESP}/minos-gen{generation}.efi")
        target.fail(f"ls {ESP}/minos-gen{generation}+*")


    with subtest("the installer refuses a computer without a TPM or without Secure Boot"):
        for machine, reason in [(noTpm, "has no TPM 2.0"), (noSecureBoot, "Secure Boot")]:
            machine.wait_for_unit("multi-user.target")
            before = machine.succeed("sha256sum < /dev/vdb")
            code, out = machine.execute("minos-install --yes --disk /dev/vdb 2>&1")
            assert code != 0 and "MinOS needs a TPM 2.0 and Secure Boot." in out and reason in out, out
            assert machine.succeed("sha256sum < /dev/vdb") == before
            machine.shutdown()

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
        ${lib.replaceStrings [ "machine." "\n" ] [ "target." "\n    " ] trial.begin}
        ${lib.replaceStrings [ "machine." "\n" ] [ "target." "\n    " ] trial.denials}

    with subtest("the health check passes on the first-boot GUI"):
        target.succeed("grep -qx 0 /proc/sys/kernel/panic")
        target.succeed("systemctl start minos-boot-check.service", timeout=300)
        target.succeed("pgrep -u minos-setup -f wayland-0")
    with subtest("the sandboxed setup daemon creates an encrypted home account"):
        request = '{"username":"alice","password":"test-passw0rd","adopt_uxp_pairing":false}'
        reply = target.succeed(
            f"echo '{request}' | runuser -u minos-setup -- socat -t300 - UNIX-CONNECT:/run/minos-setup/setup.sock",
            timeout=600,
        )
        assert json.loads(reply) == {"ok": True}, reply + target.succeed("journalctl -b -u minos-setupd")
        # From here on this device has been set up: the normal greeter.
        target.succeed("grep -qx alice /mnt/state/persist/current/var/lib/minos/setup-complete")
        target.succeed("test -e /mnt/state/home/alice.home")
        target.succeed("test -e /mnt/state/persist/current/var/lib/systemd/home/alice.identity")

    with subtest("the first-boot key is retired and the recovery key opens the disk"):
        target.succeed("test -e /dev/tpmrm0")
        target.succeed(f"test ! -e {ESP}/.firstboot-tpm2.key")
        target.succeed(f"printf %s '{recovery_key}' | cryptsetup open --test-passphrase --key-file=- {DEVICE}")
        target.fail(f"printf %s '{firstboot_key}' | cryptsetup open --test-passphrase --key-file=- {DEVICE}")

    with subtest("Secure Boot enforces the machine's keys and the TPM is sealed"):
        target.succeed("bootctl status 2>/dev/null | grep -q 'Secure Boot: enabled'")
        target.succeed(f"cryptsetup luksDump {DEVICE} | grep -q systemd-tpm2")

    ${lib.optionalString withKeyService ''
      with subtest("the key service runs and makes a key"):
          first_key = device_key()
    ''}
    with subtest("tampered releases are refused"):
        target.succeed(f"echo from-gen1 > {STATE}/state-file")
        # Ownership and a setgid bit, which checkpoints must carry over.
        target.succeed(f"install -d -o nobody -g nogroup -m 2750 {STATE}/owned")
        for repo in ["bad-uki", "bad-signature"]:
            target.fail(f"minos-updater pull --source /run/repo/{repo}")
            target.fail(f"ls {ESP} | grep -E 'minos-gen[24]'")
            assert watermark()["watermark"] == 1, watermark()

    with subtest("signed update to generation 2 is staged, booted and blessed"):
        pull("g2")
        target.succeed("test \"$(stat -c '%U %G %a' /mnt/state/persist/gen-1/var/lib/uxp/owned)\" = 'nobody nogroup 2750'")
        target.succeed(f"test -e {ESP}/minos-gen2+3.efi")
        target.succeed("mkdir /var/lib/fprint/alice && echo finger > /var/lib/fprint/alice/7")
        target.succeed("echo said-by-gen1 | systemd-cat -t minos-test")
        target.shutdown()
        boot(2)
        assert_blessed(2)
        target.succeed("grep -qx finger /var/lib/fprint/alice/7")
        target.succeed("test \"$(journalctl -b -1 -t minos-test -o cat)\" = said-by-gen1")
        # Whoever is in wheel may read the journal, and it does not keep the volume busy.
        target.succeed("getfacl -p /var/log/journal | grep -qx 'group:wheel:r-x'")
        target.succeed("journalctl -b -k | grep -q 'XFS .*Ending clean mount'")
        ${lib.optionalString withKeyService "assert device_key() == first_key, 'the update lost the UXP key'"}
        target.succeed(f"grep -qx from-gen1 {STATE}/state-file")
        target.succeed("journalctl -b -u minos-boot-check | grep -q 'login screen stable'")
        # Counted boot: panics still reboot.
        target.succeed("grep -qx 60 /proc/sys/kernel/panic")

    with subtest("a blessed generation whose check later fails is not rebooted"):
        boot_id = target.succeed("cat /proc/sys/kernel/random/boot_id")
        target.succeed("touch /run/minos-test-break-greeter && systemctl stop boot-complete.target")
        target.succeed("systemctl restart greetd.service || true")
        target.fail("systemctl restart minos-boot-check.service")
        target.succeed("systemctl restart minos-boot-guard.service")
        target.wait_until_succeeds("journalctl -b | grep -q 'not rebooting: generation 2 is already blessed'")
        assert target.succeed("cat /proc/sys/kernel/random/boot_id") == boot_id
        # On a fast machine the greeter has failed often enough by now to hit systemd's start limit.
        target.succeed(
            "rm /run/minos-test-break-greeter && systemctl reset-failed greetd.service && systemctl restart greetd.service"
        )

    with subtest("older generations are refused"):
        out = target.succeed("minos-updater pull --source /run/repo/g1")
        assert "up-to-date" in out, out
        target.fail(
            "uxp-boot stage-update --release /run/repo/g1/releases/gen-1.json "
            "--uki /run/repo/g1/ukis/minos-gen1.efi "
            "--pubkey /mnt/state/persist/current/etc/minos/publisher.pub"
        )
        assert watermark()["watermark"] == 2, watermark()

    with subtest("a crash-looping or hanging generation 3 falls back to 2 by itself"):
        pull("g3")
        target.succeed(f"echo after-staging > {STATE}/after-staging")
        target.shutdown()
        target.start(allow_reboot=True)
        for failure in ["boot-complete.target failed", "no verdict", "boot-complete.target failed"]:
            wait_for_reboot(f"generation 3 failed .{failure}")
        reconnect()
        check_booted(2)
        assert_blessed(2)
        target.succeed(f"grep -qx from-gen1 {STATE}/state-file")
        target.succeed(f"grep -qx after-staging {STATE}/after-staging")
        target.succeed(f"test ! -e {STATE}/gen3-only")
        target.succeed(f"test \"$(stat -c '%U %G %a' {STATE}/owned)\" = 'nobody nogroup 2750'")
        failed = "/mnt/state/persist/failed-3/var/lib/uxp"
        target.succeed(f"grep -qx from-gen3 {failed}/state-file")
        target.succeed(f"test $(wc -l < {failed}/gen3-only) = 3")
        log = verdict(3)
        for attempt in [1, 2, 3]:
            assert f"boot attempt {attempt}:" in log, log
        # The reason comes first, whatever else the boot logged.
        reasons = log.split("-- journal")[0]
        assert "did not stay up" in reasons, log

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

    with subtest("a blessed boot with a failing check stays up"):
        target.succeed("grep -qx 0 /proc/sys/kernel/panic")
        target.succeed("touch /run/minos-test-break-greeter && systemctl restart greetd.service || true")
        target.fail("systemctl start boot-complete.target")
        target.succeed("systemctl restart minos-boot-guard.service && sleep 20")
        target.fail("journalctl -b | grep -q 'minos-boot: generation'")
        target.succeed("rm /run/minos-test-break-greeter")

    with subtest("generation 4: initrd failure reboots; a logged-in user is not rebooted"):
        target.succeed("minos-updater pull --source /run/repo/g4")
        target.shutdown()
        target.start(allow_reboot=True)
        wait_for_reboot("generation 4 failed in the initrd")
        reconnect()
        target.wait_for_unit("multi-user.target")
        target.succeed("grep -qw minos.gen=4 /proc/cmdline")
        target.succeed("systemd-run -p PAMName=login -p User=root -E XDG_SESSION_CLASS=user sleep infinity")
        target.wait_until_succeeds("loginctl list-sessions --no-legend | grep -w root", timeout=60)
        boot_id = target.succeed("cat /proc/sys/kernel/random/boot_id")
        target.wait_until_succeeds(
            "journalctl -b | grep -q 'generation 4 failed .*a user is logged in'", timeout=600
        )
        assert target.succeed("cat /proc/sys/kernel/random/boot_id") == boot_id
        assert watermark()["blessed_generation"] == 2, watermark()
        # The user reboots; the third attempt fails unattended and generation 2 returns.
        target.shutdown()
        target.start(allow_reboot=True)
        wait_for_reboot("generation 4 failed .boot-complete.target failed")
        reconnect()
        check_booted(2)
        assert_blessed(2)
        assert "a user is logged in" in verdict(4)

    with subtest("with Secure Boot off the installed system stops before unlocking the disk"):
        target.shutdown()
        # The same disk in a machine whose firmware has no Secure Boot.
        insecure.start()
        insecure.wait_for_console_text("MinOS needs a TPM 2.0 and Secure Boot. Secure Boot is off", timeout=600)
        insecure.wait_for_console_text("reboot: Restarting system", timeout=300)
        assert "Please enter passphrase" not in insecure.get_console_log()
  '' + lib.replaceStrings [ "machine." ] [ "target." ] trial.denials;
}
