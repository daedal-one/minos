# The installer used by touch alone, on the console of a 2560x1600 tablet: choose a disk, type the
# end of the recovery key on the keypad, and hold the button that erases the disk.
#
# The repository is an empty stand-in, so the installation itself stops right after partitioning;
# minos-update tests that part.
{ pkgs, self }:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;
  profile =
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit system;
      modules = [
        (import ../profiles/installer.nix {
          inherit self;
          releaseArtifacts = {
            efiArch = "x64";
            systemdBootEfi = "/nonexistent";
            bootstrapRepo = "/nonexistent";
          };
        })
      ];
    }).config;
  minosInstall = profile.system.build.minosInstall;
in
pkgs.testers.nixosTest {
  name = "installer-touch";

  nodes.machine = {
    # The console as the USB stick has it.
    console.colors = profile.console.colors;
    boot.kernelPackages = profile.boot.kernelPackages;
    boot.consoleLogLevel = lib.mkForce 3;
    boot.initrd.kernelModules = [ "virtio_gpu" ];
    boot.kernelModules = [ "dm_crypt" ];
    boot.supportedFilesystems = [
      "vfat"
      "xfs"
    ];

    environment.systemPackages = [ minosInstall ];
    environment.etc."minos-installer/repo/publisher.pub".text = "none";
    services.getty.autologinUser = "root";
    programs.bash.loginShellInit = ''
      if [ "$(tty)" = /dev/tty1 ] && [ ! -e /run/installer-ran ]; then
        touch /run/installer-ran
        minos-install --reboot
      fi
    '';

    virtualisation = {
      useEFIBoot = true;
      efi.OVMF = pkgs.OVMFFull;
      tpm.enable = true;
      memorySize = 2048;
      cores = 4;
      emptyDiskImages = [
        4096
        4096
      ];
      qemu.options = [
        "-vga none -device virtio-gpu-pci,xres=2560,yres=1600"
        "-device virtio-multitouch-pci"
        "-qmp unix:touch.sock,server=on,wait=off"
      ];
    };
  };

  testScript = ''
    import base64
    import json
    import re
    import socket
    import time

    COLS, ROWS = 160, 50


    class Finger:
        def __init__(self):
            self.sock = socket.socket(socket.AF_UNIX)
            self.sock.connect(str(machine.state_dir / "touch.sock"))
            self.file = self.sock.makefile("rw")
            self.file.readline()
            self.command("qmp_capabilities")
            self.id = 0

        def command(self, name, **arguments):
            self.file.write(json.dumps({"execute": name, "arguments": arguments}) + "\n")
            self.file.flush()
            while True:
                answer = json.loads(self.file.readline())
                if "event" not in answer:
                    assert "return" in answer, answer
                    return

        def send(self, kind, position=None):
            # As a touchscreen's driver has it: the contact ends when its id becomes -1.
            contact = {"slot": 0, "tracking-id": -1 if kind == "end" else self.id}
            events = [{"type": "mtt", "data": {"type": kind, "axis": "x", "value": 0, **contact}}]
            for axis, value in zip("xy", position or ()):
                data = {"type": "data", "axis": axis, "value": int(value * 0x7FFF), **contact}
                events.append({"type": "mtt", "data": data})
            self.command("input-send-event", events=events)

        def down(self, position):
            self.id += 1
            self.send("begin", position)

        def up(self):
            self.send("end")
            time.sleep(0.4)

        def tap(self, position):
            self.down(position)
            time.sleep(0.05)
            self.up()


    def screen():
        """The console's text, 32 bits per character."""
        data = machine.succeed("base64 -w0 /dev/vcsu1")
        text = base64.b64decode(data).decode("utf-32-le")
        assert len(text) == COLS * ROWS, len(text)
        return [text[i : i + COLS] for i in range(0, len(text), COLS)]


    def wait_for(text):
        for _ in range(60):
            lines = screen()
            if any(text in line for line in lines):
                return lines
            time.sleep(0.5)
        raise Exception(f"{text!r} not shown:\n" + "\n".join(lines))


    def find(pattern):
        """The middle of the text matching the pattern's group, as a share of the screen."""
        for row, line in enumerate(screen()):
            if match := re.search(pattern, line):
                return ((match.start(1) + match.end(1)) / 2 / COLS, (row + 0.5) / ROWS)
        raise Exception(f"{pattern!r} not shown:\n" + "\n".join(screen()))


    def key(ch):
        return find(rf"│ +({ch}) +│")


    def disk_is_empty(dev):
        machine.succeed(f"cmp -n 1048576 {dev} /dev/zero")


    machine.start(allow_reboot=False)
    machine.wait_for_unit("multi-user.target")

    lines = wait_for("Select Target Internal Disk")
    finger = Finger()
    wait_for("Rescue Shell (needs a keyboard)")
    print("\n".join(lines))
    machine.screenshot("1-disk")

    with subtest("a tap selects a disk"):
        disks = sorted(set(re.findall(r"/dev/vd[a-z]", "".join(lines))))
        empty = [d for d in disks if machine.execute(f"cmp -n 1048576 {d} /dev/zero")[0] == 0]
        assert len(empty) == 2, (disks, empty)
        other, target = empty
        finger.tap(find(rf"({target}) "))
        wait_for(f"Continue with {target}")
        finger.tap(find("(Continue with)"))

    with subtest("the keypad types the recovery key"):
        lines = wait_for("SAVE YOUR RECOVERY KEY")
        last8 = next(m[1] for line in lines if (m := re.search(r"last 8 characters \((\w{8})\)", line)))
        for ch in last8[:3]:
            finger.tap(key(ch))
        wait_for("[3/8]")
        machine.screenshot("2-recovery")
        finger.tap(find("(Delete)"))
        wait_for("[2/8]")
        finger.tap(find("(I Have Saved This Key)"))
        wait_for("does not match")
        # The keyboard still works next to it.
        machine.send_key(last8[2])
        wait_for("[3/8]")
        for ch in last8[3:]:
            finger.tap(key(ch))
        wait_for("OK]")
        machine.screenshot("3-recovery-typed")
        finger.tap(find("(I Have Saved This Key)"))

    with subtest("nothing but a full hold erases the disk"):
        wait_for("WILL BE PERMANENTLY ERASED")
        machine.screenshot("4-confirm")
        hold = find("(Hold for 2 seconds)")
        finger.tap(hold)
        finger.down(hold)
        time.sleep(1.2)
        machine.screenshot("5-holding")
        finger.up()
        time.sleep(2)
        wait_for("Hold for 2 seconds")
        finger.down(hold)
        time.sleep(0.5)
        finger.send("update", (hold[0], 0.95))
        time.sleep(2.5)
        finger.up()
        wait_for("Hold for 2 seconds")
        disk_is_empty(target)

        finger.down(hold)
        machine.wait_until_succeeds(f"! cmp -n 1048576 {target} /dev/zero", timeout=30)
        finger.up()
        disk_is_empty(other)

    with subtest("a failed installation can be left by touch"):
        wait_for("INSTALLATION FAILED")
        machine.screenshot("6-failed")
        finger.tap(find("(Restart)"))
        machine.wait_for_shutdown()
  '';
}
