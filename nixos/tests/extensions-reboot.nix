# System extensions on a real installation: publish, enable, reboot, use, disable, reboot.
#
# Only the initrd mounts extensions, from the encrypted disk into the read-only store, so this
# boots the published UKI from the installed disk (see installed-machine.nix).
{ pkgs, self }:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;
  machine = import ./installed-machine.nix { inherit pkgs self; };
  inherit (machine) uxpBoot;

  release = machine.release 1 [
    {
      minos.containers.enable = true;
      minos.baseTools.enable = true; # man
    }
  ];

  # None of the developer extensions brings a service.
  hello = import ../lib/extension-builder.nix {
    inherit pkgs lib;
    name = "hello";
    summary = "A service, for the test";
    packages = [ (pkgs.writeShellScriptBin "minos-hello" "echo hello") ];
    exports = {
      systemd_units = [
        "${pkgs.writeTextDir "minos-hello.service" ''
          [Service]
          Type=oneshot
          RemainAfterExit=yes
          ExecStart=${pkgs.coreutils}/bin/touch /run/minos-hello-ran
        ''}/minos-hello.service"
      ];
      enabled_units = [ "minos-hello.service" ];
    };
  };
  extensions = {
    inherit (import ../lib/dev-extensions.nix { inherit pkgs; }) dev-containers dev-hardware;
    inherit hello;
  };

  image = pkgs.dockerTools.buildImage {
    name = "minos-test";
    tag = "latest";
    copyToRoot = pkgs.busybox;
    config.Cmd = [ "/bin/sh" ];
  };

  # `os` is what a publisher shares; `forged` offers a changed extension under the old signature.
  repoImage =
    pkgs.runCommand "minos-extensions-test-repo"
      {
        nativeBuildInputs = [
          uxpBoot
          pkgs.squashfsTools
          pkgs.jq
        ];
      }
      ''
        uxp-boot keygen --out "$TMPDIR/keys" >/dev/null
        export HOME="$TMPDIR" UXP_BOOT=uxp-boot
        mkdir -p "$TMPDIR/image/os" "$out"
        cd "$TMPDIR/image"
        uxp-boot publish --repo os --store-root /nix/store \
          --paths-file ${release.closure}/store-paths --uki ${release.uki} --rescue-uki ${release.rescueUki} \
          --gen 1 --channel stable --arch ${system} --seed "$TMPDIR/keys/publisher.seed"
        cp ${release.systemdBootEfi} os/ukis/systemd-boot${release.efiArch}.efi
        ${lib.concatStrings (
          lib.mapAttrsToList (name: bundle: ''
            bash ${../../scripts/publish-extension.sh} --repo os --seed "$TMPDIR/keys/publisher.seed" \
              --name ${name} --revision 1 --bundle ${bundle}
          '') extensions
        )}
        cp ${image} image.tar.gz

        cp -al os forged
        grep -rl '"name": *"hello"' forged/extensions | while read -r f; do
          jq '(.. | objects | select(has("revision")) | .revision) = 2' "$f" > changed.json
          rm "$f"
          mv changed.json "$f"
        done
        mksquashfs . "$out/repo.img" -all-root -comp zstd -processors "$NIX_BUILD_CORES" -no-progress
      '';
in
pkgs.testers.nixosTest {
  name = "minos-extensions-reboot";

  nodes.installer = machine.installer {
    ovmf = machine.firmware;
    minosInstall = machine.minosInstall release;
    diskSize = 16384;
  };

  nodes.target = {
    imports = [
      (machine.installed {
        ovmf = machine.firmware;
        inherit repoImage;
      })
    ];
    # A board with a USB serial port, for the device rules of dev-hardware.
    virtualisation.qemu.options = [
      "-device qemu-xhci,id=boards"
      "-chardev null,id=board"
      "-device usb-serial,bus=boards.0,chardev=board,always-plugged=on"
    ];
  };

  testScript = ''
    import json
    import os
    import select
    import shlex

    REPO = "/run/repo/os"
    PASSWORD = "test-passw0rd"


    def booted():
        target.wait_for_unit("multi-user.target")
        target.execute("systemctl is-system-running --wait")
        target.succeed("mkdir -p /run/repo && mount -o ro /dev/disk/by-id/virtio-repo /run/repo")


    def reboot():
        before = target.succeed("cat /proc/sys/kernel/random/boot_id")
        target.execute("systemd-run --on-active=1 systemctl reboot")
        target.wait_for_console_text("reboot: Restarting system", timeout=300)
        # Drop what the last boot sent on the root shell's socket.
        shell = target.shell
        assert shell
        while select.select([shell], [], [], 0)[0]:
            shell.recv(4096)
        target.connected = False
        target.connect()
        booted()
        assert target.succeed("cat /proc/sys/kernel/random/boot_id") != before


    def log_in():
        """Opens a session, which starts the user's systemd."""
        target.succeed(f"PASSWORD={PASSWORD} homectl activate alice")
        target.succeed("systemd-run -p PAMName=login -p User=alice -E XDG_SESSION_CLASS=user sleep infinity")
        uid = target.succeed("id -u alice").strip()
        target.wait_until_succeeds(f"systemctl is-active user@{uid}.service", timeout=60)


    def as_alice(command):
        return (
            "systemd-run --machine=alice@.host --user --quiet --collect --pipe --wait "
            f"/run/current-system/sw/bin/bash -lc {shlex.quote(command)} 2>&1"
        )


    def alice(command):
        return target.succeed(as_alice(command))


    def sudo(command):
        return alice(f"echo {PASSWORD} | sudo -S -p ''' {command}")


    with subtest("minos-install installs MinOS"):
        installer.wait_for_unit("multi-user.target")
        installer.succeed("mkdir -p /run/repo && mount -o loop,ro ${repoImage}/repo.img /run/repo")
        installer.succeed(f"minos-install --yes --disk /dev/vdb --repo {REPO} 2>&1")
        installer.shutdown()

    os.environ["NIX_DISK_IMAGE"] = str(installer.state_dir / "empty0.qcow2")

    with subtest("first boot: an account with an encrypted home"):
        target.start(allow_reboot=True)
        booted()
        request = json.dumps({"username": "alice", "password": PASSWORD, "adopt_uxp_pairing": False})
        reply = target.succeed(
            f"echo '{request}' | runuser -u minos-setup -- socat -t300 - UNIX-CONNECT:/run/minos-setup/setup.sock",
            timeout=600,
        )
        assert json.loads(reply) == {"ok": True}, reply + target.succeed("journalctl -b -u minos-setupd")
        log_in()

    with subtest("the user can look at the extensions on offer"):
        offered = alice(f"minos-ext list --repo {REPO}")
        for name in ["dev-containers", "dev-hardware", "hello"]:
            assert name in offered, offered
        info = alice(f"minos-ext info dev-containers --repo {REPO}")
        assert "Requires: containers" in info and "Podman" in info, info

    with subtest("a forged extension and a user without sudo are refused"):
        target.fail("minos-ext enable hello --repo /run/repo/forged")
        target.fail(as_alice(f"minos-ext enable hello --repo {REPO}"))
        target.fail("grep hello /mnt/state/persist/current/etc/minos/extensions.json")

    with subtest("enabling changes nothing before the reboot"):
        for name in ["dev-containers", "dev-hardware", "hello"]:
            out = sudo(f"minos-ext enable {name} --repo {REPO}")
            assert "reboot to activate" in out, out
        target.fail(as_alice("command -v podman || command -v adb || command -v minos-hello"))

    with subtest("after a reboot the tools work for the user"):
        reboot()
        layers = target.succeed("findmnt -no OPTIONS /nix/store")
        for name in ["dev-containers", "dev-hardware", "hello"]:
            assert f"ext-{name}.erofs.mnt" in layers, layers
        # The extended system is as healthy as the plain one.
        target.succeed("test -e /boot/EFI/Linux/minos-gen1.efi")
        target.fail("journalctl -b | grep -E 'ordering cycle|failed to activate extensions'")
        log_in()
        assert "podman version" in alice("podman --version")
        assert "Android Debug Bridge" in alice("adb version")
        assert "podman run" in alice("man podman-run | cat")
        # Commands of the base image win over those of extensions.
        assert alice("command -v git").strip() == "/run/current-system/sw/bin/git"

    with subtest("rootless Podman works on the installed system"):
        alice("podman load -i /run/repo/image.tar.gz")
        assert alice("podman run --rm --user 1000:1000 localhost/minos-test id -u").strip() == "1000"
        alice("podman run --rm -v data:/data localhost/minos-test sh -c 'echo kept > /data/f && chown 1000 /data/f'")

    with subtest("the device rules apply to a connected board"):
        target.succeed("udevadm wait --timeout=30 /dev/ttyUSB0 || { lspci; lsusb; lsmod; journalctl -b -k -g usb; exit 1; } >&2")
        target.succeed("udevadm info /dev/ttyUSB0 | grep -E '^E: TAGS=.*:uaccess:'")

    with subtest("the service of an extension starts at boot"):
        target.succeed("systemctl is-active minos-hello.service && test -e /run/minos-hello-ran")

    with subtest("a disabled extension is gone after a reboot, a damaged one is skipped"):
        sudo("minos-ext disable dev-hardware")
        cid = json.loads(target.succeed("cat /mnt/state/persist/current/etc/minos/extensions.json"))
        cid = next(e["erofs_cid"] for e in cid["enabled"] if e["name"] == "hello")
        target.succeed(f"f=$(find /mnt/state/cache -name '*{cid}*.erofs') && test -n \"$f\" && echo damaged >> $f")
        assert "Android Debug Bridge" in alice("adb version")
        reboot()
        layers = target.succeed("findmnt -no OPTIONS /nix/store")
        assert "ext-dev-containers" in layers, layers
        assert "ext-dev-hardware" not in layers and "ext-hello" not in layers, layers
        target.fail("systemctl cat minos-hello.service")
        target.succeed("udevadm wait --timeout=30 /dev/ttyUSB0")
        target.fail("udevadm info /dev/ttyUSB0 | grep -E '^E: TAGS=.*:uaccess:'")
        log_in()
        target.fail(as_alice("command -v adb || command -v minos-hello"))
        # Images and volumes are in the user's home.
        assert alice("podman run --rm -v data:/data localhost/minos-test cat /data/f").strip() == "kept"
  '';
}
