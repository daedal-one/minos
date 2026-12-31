# The MinOS launcher in the desktop: the blur behind it is as large as the card, Restart asks, and
# the old COSMIC launcher is left only as the window switcher.
{ pkgs, self }:
let
  greetdLoginPy = import ./greetd-login.nix { inherit pkgs; };
in
pkgs.testers.nixosTest {
  name = "launcher-desktop";
  skipTypeCheck = true;
  enableOCR = true;
  extraPythonPackages = p: [ p.pillow ];

  nodes.machine = {
    imports = [ self.nixosModules.default ];
    minos.cosmic.enable = true;
    # Our build of cosmic-settings.
    minos.cosmic.hudBridge = true;
    users.users.alice = {
      isNormalUser = true;
      password = "secret123";
      extraGroups = [ "wheel" "video" ];
    };
    environment.systemPackages = [ pkgs.python3 ];
    virtualisation.memorySize = 4096;
    virtualisation.cores = 4;
    virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
  };

  testScript = ''
    import csv
    import json
    import os
    import shlex
    import subprocess
    import tempfile
    from PIL import Image, ImageChops

    ${builtins.readFile ./screen.py}

    def key(name, down):
        machine.qmp_client.send("input-send-event", {"events": [
            {"type": "key", "data": {"key": {"type": "qcode", "data": name}, "down": down}}
        ]})

    def shot(name):
        machine.screenshot(name)
        with Image.open(os.path.join(machine.out_dir, f"{name}.png")) as picture:
            # Without the panel and the dock.
            return picture.convert("RGB").crop((0, 60, 1280, 700))

    def run_as_alice(cmd, unit):
        # Some apps fork and leave their first process.
        machine.succeed(
            f"systemd-run --user -M alice@ --collect -p RemainAfterExit=yes --unit={unit}"
            f" --setenv=PATH=/run/wrappers/bin:/run/current-system/sw/bin {cmd}"
        )

    # COSMIC blurs behind windows only when the theme says so.
    for mode in ["Dark", "Light"]:
        theme = f"/home/alice/.config/cosmic/com.system76.CosmicTheme.{mode}/v1"
        machine.wait_for_unit("multi-user.target")
        machine.succeed(f"mkdir -p {theme}")
        for part in ["frosted_windows", "frosted_system_interface"]:
            machine.succeed(f"echo true > {theme}/{part}")
    machine.succeed("chown -R alice:users /home/alice/.config")

    machine.wait_for_unit("greetd.service")
    greeter_sock = machine.wait_until_succeeds(
        "tr '\\0' '\\n' < /proc/$(pgrep -u cosmic-greeter -f 'cosmic-greeter$' | head -n1)/environ | sed -n 's/^GREETD_SOCK=//p'",
        timeout=60,
    ).strip()
    start_cosmic = machine.succeed("readlink -f /run/current-system/sw/bin/start-cosmic").strip()
    env = ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=COSMIC", "XDG_SESSION_DESKTOP=COSMIC"]
    cmd = ["/run/current-system/sw/bin/env", *env, start_cosmic]
    machine.succeed(
        f"python3 ${greetdLoginPy} {shlex.quote(greeter_sock)} alice secret123 "
        f"{shlex.quote(json.dumps(cmd))} {shlex.quote(json.dumps(env))}"
    )
    machine.wait_until_succeeds("pgrep -u alice -f cosmic-panel", timeout=90)
    machine.wait_until_succeeds("pgrep -u alice -f 'minos-launcher.*--background'", timeout=60)
    machine.sleep(15)
    point(1270, 400)
    print("LAUNCHER-ENV", machine.succeed(
        "tr '\\0' '\\n' < /proc/$(pgrep -u alice -f 'minos-launcher.*--background' | head -n1)/environ | grep -E '^(XDG_|PATH)' || true"
    ))
    desktop = shot("desktop")

    failures = []

    def check(name, test):
        try:
            with subtest(name):
                test()
        except Exception as error:
            print("FAILED", name, error)
            failures.append(name)
        key("alt", False)
        for _ in range(2):
            machine.send_key("esc")
            machine.sleep(1)

    def blur():
        machine.send_key("meta_l")
        wait_for("Search apps")
        machine.sleep(2)
        launcher = shot("launcher")
        box = ImageChops.difference(desktop, launcher).convert("L").point(lambda v: 255 if v > 6 else 0).getbbox()
        print("LAUNCHER-BOX", box)
        assert box is not None
        assert box[2] - box[0] <= 690, "wider than the card"
        assert box[3] - box[1] < 400, "the blur is higher than the card"

    def restart():
        machine.send_key("meta_l")
        wait_for("Search apps")
        machine.send_chars("restart", delay=0.1)
        machine.sleep(3)
        machine.screenshot("restart-results")
        machine.send_key("ret")
        machine.sleep(3)
        machine.screenshot("restart-dialog")
        wait_for("Cancel")

    def button():
        command = machine.succeed(
            "sed -n 's/^Exec=//p' /run/current-system/sw/share/applications/com.system76.CosmicLauncher.desktop"
        ).strip()
        print("LAUNCHER-BUTTON", command)
        assert command.endswith("/bin/minos-launcher"), command
        # The first one in the dock.
        click_at(350, 759)
        wait_for("Search apps")
        machine.screenshot("launcher-button")

    def switcher():
        for name in ["cosmic-term", "cosmic-edit"]:
            run_as_alice(f"/run/current-system/sw/bin/{name}", f"try-{name}")
            machine.sleep(6)
        before = shot("windows")
        assert ImageChops.difference(desktop, before).getbbox() is not None, "no windows"
        key("alt", True)
        machine.sleep(1)
        machine.send_key("tab")
        machine.sleep(3)
        after = shot("switcher")
        key("alt", False)
        box = ImageChops.difference(before, after).getbbox()
        print("SWITCHER-BOX", box)
        assert box is not None and box[2] - box[0] > 300, "no window switcher"

    def settings():
        run_as_alice("/run/current-system/sw/bin/cosmic-settings minos", "settings")
        wait_for("My devices")
        machine.screenshot("settings")

    check("the blur ends where the launcher ends", blur)
    check("Restart asks first", restart)
    check("the launcher button opens the MinOS launcher", button)
    check("Alt+Tab still switches windows", switcher)
    check("Settings has My devices", settings)
    assert not failures, failures
  '';
}
