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

  nodes.machine = { config, lib, ... }: {
    imports = [ self.nixosModules.default ];
    minos.cosmic.enable = true;
    minos.cosmic.pureRust = true;
    minos.cosmic.hudBridge = false;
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
    import json
    import shlex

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

    with subtest("Enrol a finger"):
        machine.succeed("fprintd-enroll -f right-index-finger carlo > /tmp/enroll 2>&1 &")
        machine.wait_until_succeeds("test -S /run/fprint-test/reader", timeout=30)
        machine.sleep(3)
        for _ in range(5):
            scan("right")
        machine.wait_until_succeeds("grep enroll-completed /tmp/enroll", timeout=30)
        assert machine.succeed("stat -c %a /var/lib/fprint").strip() == "700"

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

    # What systemd asks homed to do before the machine sleeps.
    machine.execute("homectl lock-all >&2")
    print("HOME-AFTER-LOCK-ALL", machine.succeed("homectl list --no-pager >&2; homectl list --no-pager"))
  '';
}
