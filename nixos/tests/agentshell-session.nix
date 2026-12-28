# End-to-end MinOS AgentShell Wayland session test with encrypted systemd-homed account,
# cosmic-greeter -> greetd StartSession handoff, and COSMIC -> logout -> AgentShell transition.
{ pkgs, self, selinux ? "permissive" }:
let
  inherit (pkgs) lib;
  trial = import ./selinux-trial.nix { inherit lib pkgs; mode = selinux; };

  greetdLoginPy = pkgs.writeText "greetd-login.py" ''
    import json, os, socket, struct, sys

    sock_path, user, password = sys.argv[1], sys.argv[2], sys.argv[3]
    cmd = json.loads(sys.argv[4])
    env = json.loads(sys.argv[5])

    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect(sock_path)

    def rpc(req):
        raw = json.dumps(req).encode()
        s.sendall(struct.pack("=I", len(raw)) + raw)
        hdr = b""
        while len(hdr) < 4:
            chunk = s.recv(4 - len(hdr))
            if not chunk:
                raise RuntimeError("EOF from greetd")
            hdr += chunk
        (n,) = struct.unpack("=I", hdr)
        body = b""
        while len(body) < n:
            chunk = s.recv(n - len(body))
            if not chunk:
                raise RuntimeError("EOF body from greetd")
            body += chunk
        return json.loads(body.decode())

    _ = rpc({"type": "cancel_session"})
    r = rpc({"type": "create_session", "username": user})
    while r.get("type") == "auth_message":
        amt = r.get("auth_message_type")
        resp = password if amt in ("secret", "visible") else None
        r = rpc({"type": "post_auth_message_response", "response": resp})
    assert r.get("type") == "success", f"auth failed: {r}"
    r = rpc({"type": "start_session", "cmd": cmd, "env": env})
    assert r.get("type") == "success", f"start_session failed: {r}"
    s.close()
    os.system("pkill -TERM -u cosmic-greeter -x cosmic-greeter || pkill -TERM -u cosmic-greeter || true")
  '';

  swipePy = pkgs.writeText "swipe.py" ''
    """A virtual touchpad that makes one four-finger swipe, 45 mm upwards (40 units are 1 mm)."""
    import fcntl, os, struct, time
    dx, dy = 0, -45 * 40
    fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
    KEY, ABS, PROP = 0x40045565, 0x40045567, 0x4004556E
    for ev in (1, 3): fcntl.ioctl(fd, 0x40045564, ev)
    for k in (0x110, 0x145, 0x14A, 0x14D, 0x14E, 0x14F): fcntl.ioctl(fd, KEY, k)
    for p in (0, 2): fcntl.ioctl(fd, PROP, p)
    for code, hi, res in ((0, 4000, 40), (1, 2800, 40), (0x2F, 4, 0), (0x35, 4000, 40), (0x36, 2800, 40), (0x39, 65535, 0)):
        fcntl.ioctl(fd, ABS, code)
        fcntl.ioctl(fd, 0x401C5504, struct.pack("=Hxx6i", code, 0, 0, hi, 0, 0, res))
    fcntl.ioctl(fd, 0x405C5503, struct.pack("=4H80sI", 3, 0x1234, 0x5678, 1, b"Test Touchpad", 0))
    fcntl.ioctl(fd, 0x5501)
    def ev(t, c, v): os.write(fd, struct.pack("=qqHHi", 0, 0, t, c, v))
    def syn(): ev(0, 0, 0)
    time.sleep(4)
    start = [(800 + 700 * i - dx // 2, 1400 - dy // 2) for i in range(4)]
    for i, (x, y) in enumerate(start):
        ev(3, 0x2F, i); ev(3, 0x39, 100 + i); ev(3, 0x35, x); ev(3, 0x36, y)
    ev(1, 0x14A, 1); ev(1, 0x14F, 1); ev(3, 0, start[0][0]); ev(3, 1, start[0][1]); syn()
    time.sleep(0.05)
    for n in range(1, 31):
        for i, (x, y) in enumerate(start):
            ev(3, 0x2F, i); ev(3, 0x35, x + dx * n // 30); ev(3, 0x36, y + dy * n // 30)
        ev(3, 0, start[0][0] + dx * n // 30); ev(3, 1, start[0][1] + dy * n // 30); syn()
        time.sleep(0.012)
    for i in range(4): ev(3, 0x2F, i); ev(3, 0x39, -1)
    ev(1, 0x14A, 0); ev(1, 0x14F, 0); syn()
    time.sleep(2)
  '';
in
pkgs.testers.nixosTest {
  name = "agentshell-session" + trial.suffix;
  skipTypeCheck = true;

  nodes.machine = {
    imports = [
      self.nixosModules.default
      trial.module
      trial.store
    ];
    minos.cosmic.enable = true;
    minos.cosmic.pureRust = true;
    minos.cosmic.hudBridge = false;
    minos.agentShell.enable = true;
    minos.uxp.enable = true;
    minos.uxp.fabric.enable = true;
    minos.browser.enable = true;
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
    environment.systemPackages = [ pkgs.python3 pkgs.openssl pkgs.curl ];
    virtualisation.memorySize = 4096;
    virtualisation.cores = 4;
    virtualisation.diskSize = 8192;
    virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
  };

  testScript = { nodes, ... }: ''
    import json
    import shlex

    # The machine sees the whole store of the build host: take the sessions of its own system.
    sessions = "${nodes.machine.services.displayManager.sessionData.desktops}/share/wayland-sessions"

    machine.wait_for_unit("graphical.target")
    machine.wait_for_unit("systemd-homed.service")
    machine.wait_for_unit("greetd.service")
    ${trial.begin}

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

    with subtest("Greeter daemon lists the homed account"):
        # getpwent cannot enumerate homed accounts on NixOS, so the greeter used to have no user.
        machine.succeed(
            "busctl call com.system76.CosmicGreeter /com/system76/CosmicGreeter "
            "com.system76.CosmicGreeter GetUserData | grep -qF carlo"
        )

    with subtest("COSMIC login and logout"):
        greeter_sock = machine.wait_until_succeeds(
            "tr '\\0' '\\n' < /proc/$(pgrep -u cosmic-greeter -f 'cosmic-greeter$' | head -n1)/environ | sed -n 's/^GREETD_SOCK=//p'",
            timeout=60,
        ).strip()
        start_cosmic = machine.succeed(f"sed -n 's/^Exec=//p' {sessions}/cosmic.desktop").strip()
        cosmic_env = ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=COSMIC", "XDG_SESSION_DESKTOP=COSMIC"]
        cosmic_cmd = ["/run/current-system/sw/bin/env", *cosmic_env, start_cosmic]
        machine.succeed(
            f"python3 ${greetdLoginPy} {shlex.quote(greeter_sock)} carlo secret123 "
            f"{shlex.quote(json.dumps(cosmic_cmd))} {shlex.quote(json.dumps(cosmic_env))}"
        )
        machine.wait_until_succeeds("pgrep -u carlo -f cosmic-panel", timeout=90)
        machine.sleep(3)
        machine.succeed("pkill -TERM -u carlo -f cosmic-session || true")
        machine.wait_until_succeeds("pgrep -u cosmic-greeter -f 'cosmic-greeter$'", timeout=60)
        machine.sleep(2)

    with subtest("AgentShell login through cosmic-greeter DesktopEntry contract"):
        greeter_sock2 = machine.wait_until_succeeds(
            "tr '\\0' '\\n' < /proc/$(pgrep -u cosmic-greeter -f 'cosmic-greeter$' | head -n1)/environ | sed -n 's/^GREETD_SOCK=//p'",
            timeout=60,
        ).strip()
        desktop_path = f"{sessions}/minos-agentshell.desktop"
        as_exec = machine.succeed(f"sed -n 's/^Exec=//p' {shlex.quote(desktop_path)}").strip()
        desktop_names = machine.succeed(f"sed -n 's/^DesktopNames=//p' {shlex.quote(desktop_path)}").strip()
        assert ";" not in desktop_names, f"DesktopNames must not contain unquoted shell metacharacters: {desktop_names}"
        session_desktop = desktop_names.split(":")[0]
        as_env = [
            "XDG_SESSION_TYPE=wayland",
            f"XDG_CURRENT_DESKTOP={desktop_names}",
            f"XDG_SESSION_DESKTOP={session_desktop}",
        ]
        as_cmd = ["/run/current-system/sw/bin/env", *as_env, as_exec]
        machine.succeed(
            f"python3 ${greetdLoginPy} {shlex.quote(greeter_sock2)} carlo secret123 "
            f"{shlex.quote(json.dumps(as_cmd))} {shlex.quote(json.dumps(as_env))}"
        )

        machine.wait_until_succeeds("pgrep -u carlo -f minos-agentshell-session", timeout=60)
        machine.wait_until_succeeds("pgrep -u carlo -f cosmic-comp", timeout=60)
        machine.wait_until_succeeds("pgrep -u carlo -f chromium", timeout=60)
        machine.wait_until_succeeds("pgrep -u carlo -f 'uxp-approve consent-agent'", timeout=60)
        machine.sleep(15)

        machine.succeed("pgrep -u carlo -f minos-agentshell-session")
        machine.succeed("pgrep -u carlo -f cosmic-comp")
        machine.succeed("pgrep -u carlo -f chromium")
        machine.succeed("pgrep -u carlo -f minosd")
        machine.succeed("pgrep -u carlo -f 'uxp-approve consent-agent'")
        machine.fail("pgrep -u cosmic-greeter -f 'cosmic-greeter$'")
        machine.succeed("curl -sf http://127.0.0.1:4319/api/health | grep -q '\"ok\":true'")
        machine.fail("journalctl -b --no-pager | grep -i 'ordering cycle'")

    def pointer(x, y, click=False):
        """Move to a point given as fractions of the screen."""
        events = [
            {"type": "abs", "data": {"axis": axis, "value": int(v * 32767)}}
            for axis, v in (("x", x), ("y", y))
        ]
        machine.qmp_client.send("input-send-event", {"events": events})
        machine.sleep(1)
        if click:
            for down in (True, False):
                event = {"type": "btn", "data": {"button": "left", "down": down}}
                machine.qmp_client.send("input-send-event", {"events": [event]})
                machine.sleep(1)

    def terminal_share(name, x, y):
        """How much of a region, in percent of the screen, shows the terminal, a neutral grey."""
        ppm = machine.state_dir / f"{name}.ppm"
        machine.send_monitor_command(f"screendump {ppm}")
        _, size, _, pixels = ppm.read_bytes().split(b"\n", 3)
        w, h = map(int, size.split())
        area = [
            pixels[(row * w + col) * 3 : (row * w + col) * 3 + 3]
            for row in range(h * y[0] // 100, h * y[1] // 100, 4)
            for col in range(w * x[0] // 100, w * x[1] // 100, 4)
        ]
        return sum(max(p) - min(p) <= 2 and 20 <= p[0] <= 34 for p in area) / len(area)

    def screen(name):
        """Take a screenshot; return how much of the docking area shows the terminal."""
        machine.screenshot(name)
        return terminal_share(name, (55, 90), (40, 75))

    def docked(name):
        """Wait for the terminal where the shell docks it; it must never show beside that place."""
        # Without KVM, as in a sandbox that may not open /dev/kvm, the terminal is slow to draw.
        beside = 0
        for _ in range(3000):
            beside = max(beside, terminal_share("beside", (18, 43), (64, 88)))
            if terminal_share("dock", (55, 90), (40, 75)) > 0.9:
                break
            machine.sleep(0.01)
        else:
            raise AssertionError("no window where the shell docks it")
        for _ in range(50):
            beside = max(beside, terminal_share("beside", (18, 43), (64, 88)))
        assert beside < 0.03, f"the window moved into place: {beside}"
        assert screen(name) > 0.9, "the window went away"

    def reopen():
        """Open the activity from the home view, then the tab of its app."""
        pointer(0.5, 0.225, click=True)
        machine.sleep(2)
        pointer(0.545, 0.182)
        for down in (True, False):
            event = {"type": "btn", "data": {"button": "left", "down": down}}
            machine.qmp_client.send("input-send-event", {"events": [event]})

    with subtest("An app opened and left at once comes up in its place"):
        machine.succeed("test -S /run/user/$(id -u carlo)/minos-mcp/stage.sock")
        # minosd closes every plain request, so a browser connection that stays is the page's
        # WebSocket, which it opens last: from then on it takes input.
        page = "ss -Htnp state established '( dport = :4319 )' | grep chrom"
        machine.wait_until_succeeds(f"{page} && sleep 2 && {page}", timeout=300)
        assert screen("shell") < 0.1, "the home view looks like the terminal"
        pointer(0.5, 0.95, click=True)
        machine.send_chars("apri terminale\n", delay=0.01)
        machine.sleep(0.2)
        # Back home before the shell has given the window a place.
        machine.send_chars("home\n", delay=0.01)
        machine.wait_until_succeeds("pgrep -u carlo -f 'cosmic-term --no-daemon'", timeout=30)
        machine.sleep(6)
        assert screen("left") < 0.1, "the window covers the home view"
        reopen()
        docked("docked")

    with subtest("The window stays when the shell is used"):
        pointer(0.5, 0.95, click=True)
        machine.sleep(2)
        assert screen("shell-clicked") > 0.9, "the window went away"

    with subtest("A four-finger swipe does not leave the shell"):
        # COSMIC would go to the next, empty workspace.
        machine.succeed("modprobe uinput && python3 ${swipePy}")
        assert screen("swiped") > 0.9, "the swipe switched workspaces"

    with subtest("A menu over the window is on top, and gives way to it again"):
        pointer(0.953, 0.034, click=True)
        machine.sleep(3)
        assert screen("calendar") < 0.5, "the calendar is under the window"
        pointer(0.2, 0.9, click=True)
        machine.sleep(3)
        assert screen("calendar-closed") > 0.9, "the window did not come back"

    with subtest("Leaving the activity hides the window"):
        pointer(0.5, 0.95, click=True)
        machine.send_chars("home\n", delay=0.1)
        machine.sleep(5)
        assert screen("home") < 0.1, "the window covers the home view"
        machine.succeed("pgrep -u carlo -f 'cosmic-term --no-daemon'")

    with subtest("The window comes back in its place"):
        reopen()
        docked("back")

    with subtest("A command docks the app it opens"):
        machine.succeed("pkill -u carlo -f 'cosmic-term --no-daemon'")
        machine.sleep(3)
        pointer(0.5, 0.95, click=True)
        machine.send_chars("home\n", delay=0.1)
        machine.sleep(3)
        assert screen("closed") < 0.1, "the closed window is still there"
        machine.send_chars("apri terminale\n", delay=0.1)
        docked("opened")

    with subtest("The session ends from the menu of the shell"):
        pointer(0.054, 0.034, click=True)
        machine.sleep(1)
        pointer(0.077, 0.528, click=True)
        machine.wait_until_succeeds("pgrep -u cosmic-greeter -f 'cosmic-greeter$'", timeout=90)
        machine.fail("pgrep -u carlo -f minos-agentshell-session")
        machine.fail("pgrep -u carlo cosmic-comp")
  '' + trial.denials;
}
