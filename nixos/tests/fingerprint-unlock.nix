# Fingerprint unlock of the COSMIC lock screen with a systemd-homed account and libfprint's
# virtual reader.
{ pkgs, self }:
let
  greetdLoginPy = import ./greetd-login.nix { inherit pkgs; };
  # The virtual reader takes one command per connection.
  scan = pkgs.writeScript "fp" ''
    #!${pkgs.python3}/bin/python3
    import socket, sys
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/fprint-test/reader")
    s.sendall(" ".join(sys.argv[1:]).encode())
  '';
in
pkgs.testers.nixosTest {
  name = "fingerprint-unlock";
  skipTypeCheck = true;
  enableOCR = true;
  extraPythonPackages = p: [ p.pillow ];

  nodes.machine = { config, lib, ... }: {
    imports = [ self.nixosModules.default ];
    minos.cosmic.enable = true;
    minos.cosmic.pureRust = true;
    # A device has no build users, and here they would fill the Users page.
    nix.nrBuildUsers = lib.mkForce 0;
    # Without any regular user it waits for an answer on the console.
    systemd.services.systemd-homed-firstboot.enable = lib.mkForce false;
    # Our build of cosmic-settings, with the fingerprints on its Users page.
    minos.cosmic.hudBridge = true;
    minos.fingerprint.enable = true;
    services.homed.enable = true;
    services.homed.settings.Home = {
      DefaultStorage = "luks";
      DefaultFileSystemType = "ext4";
    };
    security.loginDefs.settings = {
      UID_MAX = lib.mkForce 60513;
      GID_MAX = lib.mkForce 60513;
    };
    security.pam.services.greetd.text = lib.mkForce ''
      auth     substack     login
      account  include      login
      password substack     login
      session  include      login
    '';
    systemd.services.fprintd = {
      environment.FP_VIRTUAL_DEVICE = "/run/fprint-test/reader";
      serviceConfig = {
        RuntimeDirectory = "fprint-test";
        # Keep the reader's socket around between uses.
        ExecStart = [ "" "${config.services.fprintd.package}/libexec/fprintd --no-timeout" ];
      };
    };
    environment.systemPackages = [ pkgs.python3 pkgs.openssl ];
    virtualisation.memorySize = 4096;
    virtualisation.cores = 4;
    virtualisation.diskSize = 8192;
    virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
  };

  testScript = ''
    import csv
    import json
    import os
    import shlex
    import subprocess
    import tempfile
    from PIL import Image

    machine.wait_for_unit("graphical.target")
    machine.wait_for_unit("systemd-homed.service")
    machine.wait_for_unit("greetd.service")

    with subtest("A finger is not accepted anywhere in PAM"):
        machine.fail("grep -rl pam_fprintd /etc/pam.d/")

    pw_hash = machine.succeed("printf 'secret123\n' | openssl passwd -6 -stdin").strip()
    identity = {
        "userName": "carlo",
        "realName": "Carlo",
        "disposition": "regular",
        "storage": "luks",
        "fileSystemType": "ext4",
        "imagePath": "/var/lib/systemd/home/carlo.home",
        "diskSize": 512 * 1024 * 1024,
        "memberOf": ["wheel", "users", "video", "audio", "networkmanager"],
        "privileged": {"hashedPassword": [pw_hash]},
        "secret": {"password": ["secret123"]},
    }
    machine.succeed("homectl create --identity=- <<'EOF'\n" + json.dumps(identity) + "\nEOF")

    greeter_sock = machine.wait_until_succeeds(
        "tr '\\0' '\\n' < /proc/$(pgrep -u cosmic-greeter -f 'cosmic-greeter$' | head -n1)/environ | sed -n 's/^GREETD_SOCK=//p'",
        timeout=60,
    ).strip()
    start_cosmic = machine.succeed("readlink -f /run/current-system/sw/bin/start-cosmic").strip()
    env = ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=COSMIC", "XDG_SESSION_DESKTOP=COSMIC"]
    cmd = ["/run/current-system/sw/bin/env", *env, start_cosmic]
    machine.succeed(
        f"python3 ${greetdLoginPy} {shlex.quote(greeter_sock)} carlo secret123 "
        f"{shlex.quote(json.dumps(cmd))} {shlex.quote(json.dumps(env))}"
    )
    machine.wait_until_succeeds("pgrep -u carlo -f cosmic-panel", timeout=90)
    machine.wait_until_succeeds("pgrep -u carlo -f cosmic-greeter", timeout=60)
    machine.sleep(10)
    uid = machine.succeed("id -u carlo").strip()
    lockfile = f"/run/user/{uid}/cosmic-greeter-*.lock"

    def scan(finger):
        machine.succeed(f"${scan} SCAN {finger}")
        machine.sleep(3)

    def lock():
        # Repeated because the locker misses the signal while it is still starting.
        machine.wait_until_succeeds(f"loginctl lock-sessions; sleep 1; ls {lockfile}", timeout=60)
        machine.sleep(5)

    def unlocked():
        machine.wait_until_fails(f"ls {lockfile}", timeout=30)
        machine.sleep(3)

    def password():
        # Typed without a click: an empty workspace must not keep the keyboard from the lock screen.
        machine.send_chars("secret123\n")
        unlocked()

    with subtest("Without an enrolled finger there is only the password"):
        lock()
        machine.screenshot("no-finger-enrolled")
        password()

    with subtest("A program of the user cannot enrol a finger"):
        pid = machine.succeed("pgrep -u carlo -f cosmic-panel | head -n1").strip()
        machine.fail(f"pkcheck --action-id net.reactivated.fprint.device.enroll --process {pid} >&2")

    def user(cmd):
        wayland = f"$(ls /run/user/{uid} | grep -m1 -E '^wayland-[0-9]+$')"
        env = f"XDG_RUNTIME_DIR=/run/user/{uid} DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{uid}/bus WAYLAND_DISPLAY={wayland}"
        return f"su carlo -s /bin/sh -c \"{env} XDG_CURRENT_DESKTOP=COSMIC {cmd}\""

    def find(text):
        """The centre of a text on the screen, the last one if it is there more than once."""
        machine.screenshot("ocr")
        path = os.path.join(machine.out_dir, "ocr.png")
        with Image.open(path) as shot:
            grey = shot.convert("L")
        os.remove(path)
        grey = grey.resize((grey.width * 3, grey.height * 3), Image.Resampling.LANCZOS)
        found = None
        # In black on white: Tesseract misses buttons on their grey background otherwise.
        for threshold in (120, 100, 140):
            picture = grey.point(lambda v: 0 if v > threshold else 255)
            with tempfile.NamedTemporaryFile(suffix=".pgm") as file:
                picture.save(file, "PPM")
                file.flush()
                tsv = subprocess.run(["tesseract", file.name, "-", "--psm", "11", "tsv"], check=True, capture_output=True, text=True).stdout
            words = [w for w in csv.DictReader(tsv.splitlines(), delimiter="\t", quoting=csv.QUOTE_NONE) if (w["text"] or "").strip()]
            want = [w.strip(".") for w in text.split()]
            for i in range(len(words) - len(want) + 1):
                span = words[i:i + len(want)]
                if [w["text"].strip(".") for w in span] == want:
                    left, top = int(span[0]["left"]), int(span[0]["top"])
                    right = int(span[-1]["left"]) + int(span[-1]["width"])
                    found = ((left + right) // 6, (top + int(span[0]["height"]) // 2) // 3)
            if found:
                break
        return found

    def wait_for(text):
        for _ in range(15):
            if at := find(text):
                return at
            machine.sleep(1)
        machine.screenshot("missing")
        raise Exception(f"not on the screen: {text}")

    def point(x, y):
        machine.qmp_client.send("input-send-event", {"events": [
            {"type": "abs", "data": {"axis": "x", "value": x * 32767 // 1280}},
            {"type": "abs", "data": {"axis": "y", "value": y * 32767 // 800}},
        ]})
        machine.sleep(1)

    def press(button):
        for down in (True, False):
            machine.qmp_client.send("input-send-event", {"events": [{"type": "btn", "data": {"button": button, "down": down}}]})

    def click_at(x, y):
        point(x, y)
        press("left")
        machine.sleep(1)
        # Off the window, so that the pointer covers no text.
        point(1270, 100)
        machine.sleep(1)

    def click(text):
        click_at(*wait_for(text))

    def click_main():
        """The main button of a dialog, by its colour: its dark text is not recognised."""
        machine.screenshot("main")
        path = os.path.join(machine.out_dir, "main.png")
        with Image.open(path) as shot:
            image = shot.convert("RGB")
        os.remove(path)
        rows = 0
        for y in range(200, 700):
            run = best = end = 0
            for x in range(300, 1000):
                r, g, b = image.getpixel((x, y))
                run = run + 1 if r < 130 and g > 180 and b > 190 else 0
                if run > best:
                    best, end = run, x
            rows = rows + 1 if 30 < best < 250 else 0
            # Higher than the line around the window.
            if rows == 6:
                return click_at(end - best // 2, y + 10)
        machine.screenshot("missing")
        raise Exception("no main button on the screen")

    def enrolled():
        return machine.execute("find /var/lib/fprint -type f")[1].split()

    with subtest("Settings lists the reader for the user"):
        machine.succeed(user("systemd-run --user --unit=settings --setenv=WAYLAND_DISPLAY --setenv=XDG_CURRENT_DESKTOP cosmic-settings users"))
        click("Carlo")
        machine.screenshot("settings-no-finger")

    with subtest("Settings adds no finger without the password"):
        click("Add fingerprint")
        machine.screenshot("settings-choose")
        click_main()
        machine.screenshot("settings-password")
        click("Cancel")
        wait_for("not confirmed")
        machine.screenshot("settings-denied")
        assert not enrolled()

    with subtest("Settings adds a finger after the password"):
        click_main()
        machine.send_chars("secret123\n")
        wait_for("Touch the reader")
        for n in range(5):
            machine.screenshot(f"settings-scan-{n}")
            scan("right")
        machine.screenshot("settings-added")
        assert len(enrolled()) == 1, enrolled()
        assert machine.succeed("stat -c %a /var/lib/fprint").strip() == "700"
        click_main()
        machine.screenshot("settings-one-finger")

    # Root may take the reader for a user, but only when nobody has it. It is free again when busctl ends.
    claim = "busctl call net.reactivated.Fprint /net/reactivated/Fprint/Device/0 net.reactivated.Fprint.Device Claim s carlo >&2"

    with subtest("Cancelling frees the reader"):
        click("Add fingerprint")
        click_main()
        machine.send_chars("secret123\n")
        wait_for("Touch the reader")
        machine.fail(claim)
        scan("right")
        click("Cancel")
        assert not find("Touch the reader")
        assert len(enrolled()) == 1, enrolled()
        machine.succeed(claim)

    with subtest("The enrolled finger unlocks, another one does not"):
        lock()
        machine.screenshot("finger-ready")
        scan("wrong")
        machine.screenshot("finger-wrong")
        machine.succeed(f"ls {lockfile}")
        scan("right")
        unlocked()

    with subtest("Five wrong fingers require the password"):
        lock()
        for _ in range(5):
            scan("wrong")
        machine.screenshot("finger-needs-password")
        scan("right")
        machine.succeed(f"ls {lockfile}")
        password()

    with subtest("The password makes the finger work again and frees the reader"):
        lock()
        password()
        machine.succeed("fprintd-verify -f right-index-finger carlo > /tmp/verify 2>&1 & sleep 3")
        scan("right")
        machine.wait_until_succeeds("grep verify-match /tmp/verify", timeout=30)
        lock()
        scan("right")
        unlocked()

    with subtest("Settings removes a finger after the password"):
        point(780, 450)
        for _ in range(10):
            press("wheel-down")
        point(1270, 100)
        # Its button is at the end of the row.
        click_at(960, wait_for("Right index finger")[1])
        machine.screenshot("settings-remove")
        machine.send_chars("secret123\n")
        machine.sleep(5)
        machine.screenshot("settings-removed")
        assert not enrolled(), enrolled()

    def homectl(verb, password):
        # It asks again after a wrong password, and would wait for ever.
        return f"PASSWORD={password} timeout 20 homectl --no-ask-password {verb} carlo </dev/null >&2"

    def accepts(password):
        """Whether homed takes the password, which also has to open the encrypted home."""
        return machine.execute(homectl("authenticate", password))[0] == 0

    def change_password(current, new, confirm=None):
        """Fills in the open dialog and saves."""
        for label, text in (("Current password", current), ("New password", new), ("Confirm password", confirm or new)):
            x, y = wait_for(label)
            # The field is below its label.
            click_at(x, y + 28)
            machine.send_key("ctrl-a")
            machine.send_chars(text)
            machine.sleep(1)

    with subtest("Settings changes no password without the current one"):
        assert accepts("secret123") and not accepts("wrong456")
        point(780, 450)
        for _ in range(10):
            press("wheel-up")
        point(1270, 100)
        click("Change password")
        machine.screenshot("password-dialog")
        change_password("wrong456", "Tulip7-anvil-Rook")
        machine.screenshot("password-filled")
        click_main()
        wait_for("is not correct")
        machine.screenshot("password-wrong")
        assert accepts("secret123") and not accepts("Tulip7-anvil-Rook")

    with subtest("Settings refuses a weak password"):
        change_password("secret123", "abc")
        click_main()
        wait_for("easy to guess")
        machine.screenshot("password-weak")
        assert accepts("secret123") and not accepts("abc")

    with subtest("Settings changes the password"):
        change_password("secret123", "Tulip7-anvil-Rook")
        click_main()
        machine.wait_until_succeeds(homectl("authenticate", "Tulip7-anvil-Rook"), timeout=60)
        machine.sleep(2)
        assert not find("Current password")
        machine.screenshot("password-changed")
        assert not accepts("secret123")

    with subtest("Only the new password unlocks the screen"):
        lock()
        machine.send_chars("secret123\n")
        machine.sleep(8)
        machine.succeed(f"ls {lockfile}")
        machine.screenshot("password-old-refused")
        machine.send_chars("Tulip7-anvil-Rook\n")
        unlocked()

    # What systemd asks homed to do before the machine sleeps.
    machine.execute("homectl lock-all >&2")
    print("HOME-AFTER-LOCK-ALL", machine.succeed("homectl list --no-pager >&2; homectl list --no-pager"))

    with subtest("The new password opens the encrypted home again"):
        machine.succeed("systemctl stop greetd.service && loginctl terminate-user carlo")
        machine.wait_until_succeeds("homectl deactivate carlo >&2 || homectl inspect carlo | grep -E 'State:.*inactive' >&2", timeout=60)
        machine.fail(homectl("activate", "secret123"))
        machine.succeed(homectl("activate", "Tulip7-anvil-Rook"))
        machine.succeed("mountpoint /home/carlo")
  '';
}
