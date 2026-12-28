# The boot splash on a UEFI machine whose GPU driver loads only after the initrd, as on real
# hardware: it is up in the initrd already, and the display never goes without a picture until
# the greeter's compositor draws.
{ pkgs }:
let
  inherit (pkgs) lib;
  # Appends "<uptime> <driver> <who allocated the frame on screen>" on every change.
  sampler = ''
    # A device can vanish between the checks and the reads.
    set +e
    last=
    while :; do
      now=
      for dir in /sys/kernel/debug/dri/*/; do
        [ -r "$dir/state" ] && [ -r "$dir/name" ] || continue
        read -r driver _ < "$dir/name"
        owner=none
        while read -r line; do
          case $line in "allocated by = "*) owner=''${line#allocated by = }; break ;; esac
        done 2>/dev/null < "$dir/state"
        now="$driver $owner"
      done
      if [ "$now" != "$last" ]; then
        read -r uptime _ < /proc/uptime
        echo "$uptime $now" >> /run/frames
        last=$now
      fi
      sleep 0.01
    done
  '';
in
pkgs.testers.nixosTest {
  name = "boot-splash";

  nodes.machine = { config, ... }: {
    imports = [ ../modules/boot-splash.nix ];
    nixpkgs.overlays = [ (import ../lib/cosmic-comp-overlay.nix) ];
    minos.bootSplash.enable = true;

    services.desktopManager.cosmic.enable = true;
    services.displayManager.cosmic-greeter.enable = true;
    # As in the MinOS image (minos.cosmic.pureRust); nothing here is under test.
    services.orca.enable = lib.mkForce false;
    services.speechd.enable = lib.mkForce false;
    services.gvfs.enable = lib.mkForce false;
    services.geoclue2.enable = lib.mkForce false;
    services.system76-scheduler.enable = lib.mkForce false;
    services.gnome.gnome-keyring.enable = lib.mkForce false;
    users.users.alice = {
      isNormalUser = true;
      password = "test";
    };

    # The test's serial console would switch Plymouth to text, and its kernel log level would let
    # the console draw.
    boot.kernelParams = [ "plymouth.ignore-serial-consoles" ];
    boot.consoleLogLevel = lib.mkForce 3;

    boot.loader.systemd-boot.enable = true;
    boot.loader.timeout = 0;
    # The test profile puts virtio_gpu here; leave it to udev in the booted system.
    boot.initrd.kernelModules = lib.mkForce [ "virtio_balloon" "virtio_console" "virtio_rng" "dm_mod" ];

    # A udev that is still busy with the GPU when greetd starts, as on a loaded machine.
    services.udev.extraRules = ''
      ACTION=="add", SUBSYSTEM=="drm", KERNEL=="card[0-9]", DRIVERS=="virtio-pci", PROGRAM="${pkgs.writeShellScript "hold-gpu" ''
        for ((i = 0; i < 600; i++)); do
          [ "$(${config.systemd.package}/bin/systemctl show -P ActiveState greetd.service)" = inactive ] || break
          ${pkgs.coreutils}/bin/sleep 0.1
        done
        ${pkgs.coreutils}/bin/sleep 3
      ''}"
    '';

    boot.initrd.systemd.services.frames = {
      wantedBy = [ "sysinit.target" ];
      unitConfig.DefaultDependencies = false;
      conflicts = [ "initrd-switch-root.target" ];
      before = [ "initrd-switch-root.target" ];
      script = "mount -t debugfs debugfs /sys/kernel/debug 2>/dev/null || true\n" + sampler;
    };
    systemd.services.frames = {
      wantedBy = [ "sysinit.target" ];
      unitConfig.DefaultDependencies = false;
      after = [ "sys-kernel-debug.mount" ];
      script = sampler;
    };

    virtualisation.useBootLoader = true;
    virtualisation.useEFIBoot = true;
    virtualisation.memorySize = 4096;
    virtualisation.cores = 4;
    # virtio-vga, unlike virtio-gpu-pci, has a framebuffer that the firmware can hand over.
    virtualisation.qemu.options = [ "-vga none -device virtio-vga" ];
  };

  testScript = ''
    import os
    import tempfile
    import time


    def distinct_colours():
        path = os.path.join(tempfile.gettempdir(), "screen.ppm")
        machine.send_monitor_command(f"screendump {path}")
        with open(path, "rb") as file:
            data = file.read()
        os.unlink(path)
        # P6, size and depth lines, then three bytes per pixel.
        pixels = data.split(b"\n", 3)[3]
        return len({pixels[i:i + 3] for i in range(0, len(pixels), 3 * 7)})


    machine.start()
    # From the first splash until well after the handoff, what a person in front of it sees.
    seen = []
    machine.wait_for_unit("greetd.service")
    began = time.time()
    while time.time() - began < 40:
        seen.append((round(time.time() - began, 1), distinct_colours()))
        time.sleep(0.05)
    print("COLOURS", seen)
    machine.succeed("pgrep -u cosmic-greeter -f 'cosmic-greeter$'")
    machine.wait_until_fails("pgrep -x plymouthd", timeout=60)
    machine.screenshot("greeter")

    recorded = machine.succeed("cat /run/frames")
    print("FRAMES\n" + recorded)
    print(machine.succeed("journalctl -b -o short-monotonic --no-pager -u plymouth-start -u plymouth-quit -u greetd | tail -40"))
    print(machine.execute("systemd-analyze")[1])
    frames = [line.split(" ", 2) + [""] for line in recorded.splitlines()]
    frames = [(float(f[0]), f[1], f[2]) for f in frames]

    with subtest("the splash is up before the GPU driver"):
        first = next(f for f in frames if f[2] == "plymouthd")
        assert first[1] == "simpledrm", first

    with subtest("Plymouth's frame stays until the compositor's replaces it"):
        gpu = [f for f in frames if f[1] == "virtio_gpu"]
        splash = next(i for i, f in enumerate(gpu) if f[2] == "plymouthd")
        after = next(f for f in gpu[splash:] if f[2] != "plymouthd")
        assert after[2] not in ("none", "", "[fbcon]"), after
        assert all(f[2] != "none" for f in gpu[splash:]), gpu

    with subtest("the screen is never empty between the splash and the greeter"):
        assert all(colours > 8 for _, colours in seen), seen

    with subtest("Plymouth ended by itself, without failing"):
        machine.fail("journalctl -b | grep 'plymouthd.*terminated abnormally'")
        machine.fail("journalctl -b -u greetd | grep 'no GPU driver'")
        machine.succeed("systemctl is-active plymouth-quit.service plymouth-quit-wait.service")
        machine.fail("journalctl -b -u plymouth-quit | grep 'no compositor took over'")
  '';
}
