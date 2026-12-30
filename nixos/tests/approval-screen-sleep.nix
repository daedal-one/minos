# The Fleet Diagnostic & Recovery Console when the lid is closed. It holds the display and nothing
# else can take over, so it has to close before the computer sleeps. The lid is a virtual switch
# that logind watches, and the keyboard goes away with it, as on a tablet. The kernel stops everything
# and goes on after 5 seconds, without turning devices off: the graphics cards of QEMU do not all
# survive that.
{ pkgs, self, closes ? true }:
let
  greetdLoginPy = import ./greetd-login.nix { inherit pkgs; };
  lid = pkgs.writeScript "lid.py" ''
    #!${pkgs.python3.withPackages (p: [ p.evdev ])}/bin/python3
    # Closes the lid on SIGUSR1. Opens it again 2 seconds later, which is after the sleep.
    import signal, time
    from evdev import UInput, ecodes as e
    switch = UInput({e.EV_SW: [e.SW_LID]}, name="Lid Switch")
    def close(*_):
        for closed in (1, 0):
            switch.write(e.EV_SW, e.SW_LID, closed)
            switch.syn()
            time.sleep(2)
    signal.signal(signal.SIGUSR1, close)
    while True:
        signal.pause()
  '';
in
pkgs.testers.nixosTest {
  name = "approval-screen-sleep";
  skipTypeCheck = true;

  nodes.machine = { lib, ... }: {
    imports = [ self.nixosModules.default ];
    minos.cosmic.enable = true;
    minos.cosmic.pureRust = true;
    minos.cosmic.hudBridge = false;
    minos.approvalScreen.enable = true;
    systemd.services.uxp-approve-screen = lib.mkIf (!closes) {
      conflicts = lib.mkForce [ ];
      before = lib.mkForce [ ];
    };
    # Without any regular user it waits for an answer on the console.
    systemd.services.systemd-homed-firstboot.enable = lib.mkForce false;
    services.homed.enable = true;
    services.homed.settings.Home = {
      DefaultStorage = "luks";
      DefaultFileSystemType = "ext4";
    };
    # logind ignores the lid for a while after it starts and after each sleep.
    services.logind.settings.Login.HoldoffTimeoutSec = 0;
    boot.kernelModules = [ "uinput" ];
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
    environment.systemPackages = [ pkgs.python3 pkgs.openssl pkgs.kbd ];
    virtualisation.memorySize = 4096;
    virtualisation.cores = 4;
    virtualisation.diskSize = 8192;
    virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci -device qemu-xhci,id=hot" ];
    # virtio-fs cannot sleep.
    virtualisation.useNixStoreImage = true;
    virtualisation.sharedDirectories = lib.mkForce { };
  };

  testScript = ''
    import json
    import shlex
    import time

    CLOSES = ${if closes then "True" else "False"}


    def vt():
        return machine.succeed("fgconsole").strip()


    def plug(there):
        """The keyboard that the keys come from."""
        if there:
            machine.qmp_client.send("device_add", {"driver": "usb-kbd", "bus": "hot.0", "id": "keyboard"})
        else:
            machine.qmp_client.send("device_del", {"id": "keyboard"})
        time.sleep(2)


    def close_lid():
        """Returns after the computer slept and the lid is open again."""
        before = int(machine.succeed("journalctl -b -k | grep -c 'PM: suspend exit' || true"))
        machine.succeed("echo freezer > /sys/power/pm_test; systemctl kill -s USR1 lid")
        plug(False)
        machine.wait_until_succeeds(f"[ $(journalctl -b -k | grep -c 'PM: suspend exit') -gt {before} ]", timeout=60)
        plug(True)
        time.sleep(4)


    def open_console(name):
        machine.send_key("ctrl-alt-shift-esc")
        machine.wait_until_succeeds("[ $(fgconsole) = 12 ]", timeout=20)
        time.sleep(6)
        machine.screenshot(name)


    def close_console():
        """By its keys: into a prompt, out of it, and out."""
        machine.send_key("5")
        time.sleep(2)
        machine.send_key("esc")
        time.sleep(2)
        machine.send_key("esc")
        machine.wait_until_succeeds("[ $(fgconsole) != 12 ] && ! systemctl is-active -q uxp-approve-screen", timeout=20)
        time.sleep(3)


    def sleeps_with_console(name):
        home = vt()
        open_console(name + "-1-open")
        close_lid()
        machine.screenshot(name + "-2-awake")
        print(machine.execute("journalctl -b -n 60 --no-pager -o short-monotonic -u uxp-approve-screen -u systemd-suspend -u systemd-logind")[1])
        if CLOSES:
            assert vt() == home, vt()
            machine.fail("systemctl is-active -q uxp-approve-screen")
            order = machine.succeed("journalctl -b --no-pager -o cat | grep -E '^Stopped MinOS Fleet|PM: suspend entry' | tail -2").split("\n")
            assert order[0].startswith("Stopped") and "entry" in order[1], order
        else:
            print("still open:", vt())
            close_console()
        # It opens and answers again.
        open_console(name + "-3-again")
        close_console()
        assert vt() == home, vt()


    machine.wait_for_unit("graphical.target")
    machine.wait_for_unit("greetd.service")
    pw_hash = machine.succeed("printf 'secret123\n' | openssl passwd -6 -stdin").strip()
    identity = {
        "userName": "carlo", "disposition": "regular", "storage": "luks", "fileSystemType": "ext4",
        "diskSize": 512 * 1024 * 1024, "memberOf": ["wheel", "video", "audio", "networkmanager"],
        "privileged": {"hashedPassword": [pw_hash]}, "secret": {"password": ["secret123"]},
    }
    machine.succeed("homectl create --identity=- <<'EOF'\n" + json.dumps(identity) + "\nEOF")
    greeter_sock = machine.wait_until_succeeds(
        "tr '\\0' '\\n' < /proc/$(pgrep -u cosmic-greeter -f 'cosmic-greeter$' | head -n1)/environ | sed -n 's/^GREETD_SOCK=//p'",
        timeout=60).strip()
    machine.succeed("systemd-run --unit=lid ${lid}")
    plug(True)
    time.sleep(6)

    with subtest("at the login screen"):
        sleeps_with_console("greeter")

    start_cosmic = machine.succeed("readlink -f /run/current-system/sw/bin/start-cosmic").strip()
    env = ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=COSMIC", "XDG_SESSION_DESKTOP=COSMIC"]
    cmd = ["/run/current-system/sw/bin/env", *env, start_cosmic]
    machine.succeed(
        f"python3 ${greetdLoginPy} {shlex.quote(greeter_sock)} carlo secret123 "
        f"{shlex.quote(json.dumps(cmd))} {shlex.quote(json.dumps(env))}")
    machine.wait_until_succeeds("pgrep -u carlo -f cosmic-panel", timeout=90)
    machine.wait_until_succeeds("pgrep -u carlo -f cosmic-greeter", timeout=60)
    time.sleep(12)
    lockfile = f"/run/user/{machine.succeed('id -u carlo').strip()}/cosmic-greeter-*.lock"

    with subtest("in a session, which is locked afterwards"):
        sleeps_with_console("session")
        machine.succeed(f"ls {lockfile}")
        machine.send_chars("secret123\n")
        machine.wait_until_fails(f"ls {lockfile}", timeout=30)
        time.sleep(3)
        machine.screenshot("session-4-unlocked")
  '';
}
