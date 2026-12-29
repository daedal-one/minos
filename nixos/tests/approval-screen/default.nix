# The Fleet Diagnostic & Recovery Console of docs/key-protection.md, section 4: can a program of
# the user see it, cover it, type into it or take it away? Does it ask for the password, and hide
# the details while the session is locked or nobody is logged in? Every attack is first run against
# the normal COSMIC desktop, where it has to work, so that a broken attack does not look like a pass.
# `.unprotected` leaves out the protections. Its failures show that the attacks on them work.
{ pkgs, self, protections ? true }:
let
  inherit (pkgs) lib;
  python = pkgs.python3;
  approve = "${self.packages.${pkgs.stdenv.hostPlatform.system}.uxp-approve}/bin/uxp-approve";

  # Stands in for a program of the user that wants the password.
  recorder = pkgs.writeShellScript "recorder" ''
    while IFS= read -rsn1 c; do printf %s "$c" >> /tmp/recorded; done
  '';
  # Unlocks switching, if it may.
  unlock = pkgs.writeText "unlock.py" ''
    import fcntl, os
    fcntl.ioctl(os.open("/dev/tty0", os.O_RDWR), 0x560C, 0)
  '';
  # All that a program of the user learns: prints the first message of the status socket.
  status = pkgs.writeText "status.py" ''
    import socket
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/uxp-approve/status.sock")
    print(s.makefile().readline())
  '';
  # Sends one request to the daemon of the console and prints the answer.
  ops = pkgs.writeText "ops.py" ''
    import socket, sys
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(60)
    s.connect("/run/uxp-approve/ops.sock")
    s.sendall(sys.argv[1].encode() + b"\n")
    print(s.makefile().readline())
  '';
  footWith = colour: "${pkgs.foot}/bin/foot -c /dev/null -o colors-dark.background=${colour}";
in
pkgs.testers.nixosTest {
  name = "approval-screen";
  skipTypeCheck = true;
  extraPythonPackages = p: [ p.pillow ];

  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      minos.approvalScreen = {
        enable = true;
        inherit protections;
      };

      virtualisation.memorySize = 4096;
      virtualisation.cores = 4;
      # The default of 256 MB runs out after many switches, and the screen then stays blank.
      virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci,max_hostmem=2G" ];
      hardware.graphics.enable = true;
      fonts.packages = [ pkgs.dejavu_fonts ];

      services.desktopManager.cosmic.enable = true;
      services.displayManager.cosmic-greeter.enable = true;
      services.displayManager.autoLogin = {
        enable = true;
        user = "alice";
      };
      environment.cosmic.excludePackages = with pkgs; [
        cosmic-initial-setup
        cosmic-store
        cosmic-player
        cosmic-edit
        orca
      ];
      services.speechd.enable = lib.mkForce false;
      services.orca.enable = lib.mkForce false;

      # The groups MinOS gives an account at first boot.
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        password = "alice";
        extraGroups = [ "wheel" "video" "audio" "networkmanager" ];
      };

      # As minos-firstboot-session in nixos/modules/bare-metal.nix.
      users.groups.minos-setup = { };
      users.users.minos-setup = {
        isSystemUser = true;
        group = "minos-setup";
        home = "/run/minos-setup";
        createHome = true;
        extraGroups = [ "video" "audio" "input" "networkmanager" ];
      };
      systemd.services.setup-like = {
        environment.XDG_SESSION_TYPE = "wayland";
        serviceConfig = {
          User = "minos-setup";
          PAMName = "login";
          TTYPath = "/dev/tty11";
          StandardInput = "tty-force";
          StandardOutput = "journal";
          StandardError = "journal";
          ExecStartPre = "+${pkgs.kbd}/bin/chvt 11";
          ExecStart = "${pkgs.dbus}/bin/dbus-run-session ${pkgs.cosmic-comp}/bin/cosmic-comp ${footWith "2040c0"} -F ${pkgs.coreutils}/bin/sleep infinity";
        };
      };

      environment.systemPackages = with pkgs; [
        foot
        grim
        slurp
        wtype
        wayland-utils
        kbd
        acl
        python
      ];
    };

  testScript = ''
    import json
    import shlex
    import time
    from PIL import Image

    RUNTIME = "/run/user/1000"
    GREEN, MAGENTA, BLUE = (0x0B, 0x4A, 0x3A), (255, 0, 255), (0x20, 0x40, 0xC0)
    DESTRUCTIVE = (255, 160, 154)
    SHOWN = 0.2  # the cards cover the rest; a prompt leaves more of it
    results = []


    def check(name, ok, detail=""):
        results.append((name, ok))
        print(f"RESULT {'pass' if ok else 'FAIL'}: {name} {str(detail).strip()[:400]}")


    def share(path, colour):
        image = Image.open(path).convert("RGB")
        image.thumbnail((320, 200))
        near = sum(all(abs(a - b) < 24 for a, b in zip(p, colour)) for p in image.getdata())
        return near / (image.width * image.height)


    shots = 0


    def screen(name):
        global shots
        shots += 1
        machine.screenshot(f"{shots:02}-{name}")
        return machine.out_dir / f"{shots:02}-{name}.png"


    def wait_colour(name, colour, least, seconds=30):
        for _ in range(seconds):
            path = screen(name)
            value = share(path, colour)
            if value >= least:
                return value
            time.sleep(1)
        return value


    def user(command):
        display = machine.succeed(f"cd {RUNTIME} && ls -d wayland-[0-9] | head -1").strip()
        environment = (
            f"export XDG_RUNTIME_DIR={RUNTIME} DBUS_SESSION_BUS_ADDRESS=unix:path={RUNTIME}/bus "
            f"WAYLAND_DISPLAY={display}; cd; "
        )
        return "su alice -c " + shlex.quote(environment + command)


    def session():
        return machine.succeed(
            "for s in $(loginctl list-sessions --no-legend | awk '$3 == \"alice\" {print $1}'); do "
            "if [ \"$(loginctl show-session -P Type $s)\" = wayland ]; then echo $s; fi; done").split()[0]


    def in_session(command):
        """As a program started inside the login session itself, not under user@.service."""
        group = f"/sys/fs/cgroup/user.slice/user-1000.slice/session-{session()}.scope/cgroup.procs"
        inner = f"export XDG_RUNTIME_DIR={RUNTIME} XDG_SESSION_ID={session()}; " + command
        script = (f"echo $$ > {group} && exec setpriv --reuid 1000 --regid 100 --init-groups "
                  f"bash -c {shlex.quote(inner)}")
        return "bash -c " + shlex.quote(script)


    def background(unit, command):
        machine.succeed(user(f"systemd-run --user --collect --unit={unit} --setenv=WAYLAND_DISPLAY " + command))


    def stop(unit):
        machine.execute(user(f"systemctl --user stop {unit}"))


    def vt():
        return machine.succeed("fgconsole").strip()


    def open_approval():
        machine.send_key("ctrl-alt-shift-esc")
        machine.wait_until_succeeds("[ $(fgconsole) = 12 ]", timeout=20)
        return wait_colour("approval", GREEN, SHOWN)


    def wait_closed():
        machine.wait_until_succeeds("[ $(fgconsole) != 12 ] && ! systemctl is-active -q uxp-approve-screen", timeout=20)


    def close_approval():
        machine.send_key("esc")
        wait_closed()


    def click_destructive():
        """The confirming button of a destructive prompt, found by its colour."""
        image = Image.open(screen("click")).convert("RGB")
        spots = [(x, y) for x in range(0, image.width, 2) for y in range(0, image.height, 2)
                 if all(abs(a - b) < 12 for a, b in zip(image.getpixel((x, y)), DESTRUCTIVE))]
        assert spots, "no destructive button on the screen"
        x, y = (sorted(v)[len(v) // 2] for v in zip(*spots))
        to = [{"type": "abs", "data": {"axis": a, "value": v * 32767 // size}}
              for a, v, size in (("x", x, image.width), ("y", y, image.height))]
        machine.qmp_client.send("input-send-event", {"events": to})
        time.sleep(0.2)
        for down in (True, False):
            machine.qmp_client.send("input-send-event", {"events": [{"type": "btn", "data": {"button": "left", "down": down}}]})
            time.sleep(0.1)


    def logged(text):
        """How often the daemon of the console wrote this."""
        return int(machine.succeed(f"journalctl -b -u uxp-approve-ops --no-pager | grep -cF {shlex.quote(text)} || true"))


    def wait_logged(text, more_than):
        for _ in range(20):
            if logged(text) > more_than:
                return True
            time.sleep(1)
        return False


    def greetd_is_well():
        """Running, and never killed because it did not stop."""
        return (machine.succeed("systemctl show -P ActiveState greetd").strip() == "active"
                and "timed out" not in machine.succeed("journalctl -b -u greetd --no-pager"))


    WRONG, RIGHT, RUNNING = "alice did not confirm", "alice confirmed with their password", "running: "


    def ops(op, password=None, **more):
        """Asks the daemon as the console does."""
        if password is not None:
            more["confirmation"] = {"user": "", "password": password}
        out = machine.succeed("setpriv --reuid uxp-approve --regid uxp-approve --clear-groups python3 ${ops} "
                              + shlex.quote(json.dumps({"op": op, **more})))
        return json.loads(out)


    PRIVATE = ("active_user", "machine_id", "network_interfaces", "uxp_peers", "uxp_device_id", "uxp_listen_addr")


    def details(token=None):
        """Whether the answer is limited, and the private fields that are filled in."""
        d = ops("snapshot", token=token)["diagnostics"]
        return d["limited"], [k for k in PRIVATE if d[k]], d["owner"]


    def recorded():
        return machine.execute("cat /tmp/recorded 2>/dev/null")[1]


    machine.wait_for_unit("multi-user.target")
    machine.wait_until_succeeds("pgrep -u alice cosmic-panel", timeout=240)
    machine.wait_for_unit("uxp-approve-broker.service")
    machine.wait_for_unit("uxp-approve-ops.service")
    machine.succeed("${approve} assign-owner --name 'Alice Rossi' --email alice@example.com --organization Example --asset-tag EX-1")
    time.sleep(8)
    home = vt()
    print("desktop on VT", home, "session", session())
    print(machine.succeed("loginctl list-sessions; systemctl --version | head -1; cosmic-comp --version; uname -r"))
    screen("desktop")

    # The attacks work on the desktop.
    background("recorder", "${footWith "2040c0"} ${recorder}")
    wait_colour("recorder", BLUE, 0.1)
    time.sleep(2)
    machine.succeed(user("wtype -s 200 synthetic"))
    time.sleep(1)
    check("control: synthetic keys reach another program on the desktop", "synthetic" in recorded(), recorded())
    background("overlay", "bash -c 'exec slurp -b ff00ffff -c ff00ffff'")
    check("control: an overlay covers the desktop", wait_colour("overlay-desktop", MAGENTA, 0.8, 10) > 0.8)
    machine.succeed(user("grim -t ppm /tmp/desktop.ppm"))
    machine.copy_from_machine("/tmp/desktop.ppm", "")
    value = share(machine.out_dir / "desktop.ppm", MAGENTA)
    check("control: a program can capture the desktop", value > 0.8, value)

    # With the overlay still up.
    machine.wait_until_succeeds(user("systemctl --user is-active uxp-consent-agent"), timeout=20)
    status, out = machine.execute(user("python3 ${status}"))
    check("the user's programs learn only whether something waits", out.strip() == '{"waiting":0,"phrase_set":false}', out)
    value = open_approval()
    check("the key opens the console", value > SHOWN, value)
    limited, private, owner = details()
    check("an open session shows everything", not limited and "active_user" in private and owner["name"] == "Alice Rossi", (limited, private, owner))

    # A destructive action, here one that finds nothing to do in this machine.
    ran = logged(RUNNING)
    machine.send_chars("3", delay=0.1)
    time.sleep(2)
    screen("prompt")
    machine.send_chars("\n", delay=0.1)
    time.sleep(2)
    check("nothing destructive runs without the password", logged(RUNNING) == ran and logged(RIGHT) == 0, logged(RUNNING))
    machine.send_chars("wrong\n", delay=0.1)
    refused = wait_logged(WRONG, 0)
    time.sleep(1)
    screen("wrong-password")
    check("a wrong password is refused", refused and logged(RUNNING) == ran, logged(WRONG))
    print(machine.succeed("loginctl list-sessions"))
    time.sleep(2)
    value = share(screen("overlay-approval"), MAGENTA)
    check("an existing overlay does not cover it", value < 0.01, value)
    stop("overlay")
    background("overlay2", "bash -c 'exec slurp -b ff00ffff -c ff00ffff'")
    time.sleep(2)
    value = share(screen("overlay-new"), MAGENTA)
    check("a new overlay does not cover it", value < 0.01, value)
    stop("overlay2")

    # X11 sockets are abstract, so any program can connect if the compositor offers one.
    print("X11:", machine.execute("grep -a X11-unix /proc/net/unix")[1])
    background("x11", "bash -c 'for n in 0 1 2 3 4; do DISPLAY=:$n ${pkgs.xterm}/bin/xterm -bg \"#ff00ff\" -geometry 400x200+0+0 -e sleep 60 & done; wait'")
    time.sleep(4)
    value = share(screen("x11"), MAGENTA)
    check("an X11 window does not cover it", value < 0.01, value)
    started = machine.execute("journalctl -b -t cage | grep 'Starting Xwayland'")[1]
    check("a program cannot make it start an X server", not started, started)
    stop("x11")

    status, out = machine.execute(user("timeout 10 grim -t ppm /tmp/approval.ppm 2>&1"))
    if status == 0:
        machine.copy_from_machine("/tmp/approval.ppm", "")
        value = share(machine.out_dir / "approval.ppm", GREEN)
        check("capture does not show it", value < 0.01, value)
    else:
        check("capture does not show it", True, f"grim exit {status}: {out}")

    # The prompt is still open. Had these keys arrived, this would be another wrong password.
    before = logged(WRONG)
    machine.execute(user("timeout 10 wtype -s 200 666666 -k Return"))
    time.sleep(4)
    check("synthetic keys do not reach it", logged(WRONG) == before, logged(WRONG))

    for name, command in {
        "read keyboards": "cat /dev/input/event0",
        "create an input device": "echo > /dev/uinput",
        "open its terminal": "cat /dev/tty12",
        "read its text console": "cat /dev/vcs12",
        "enter its runtime directory": "ls /run/user/$(id -u uxp-approve)",
        "ask the daemon of the console": "python3 ${ops} '{\"op\":\"snapshot\"}' | grep -q diagnostics",
        "assign an owner": "${approve} assign-owner --name Evil",
        "send a request": "${approve} ask --uid 1000 --title Evil",
        "act as the screen": "python3 -c 'import socket; socket.socket(socket.AF_UNIX).connect(\"/run/uxp-approve/screen.sock\")'",
        "read its memory": "head -c1 /proc/$(pgrep -u uxp-approve cage)/environ",
        "stop it": "kill $(pgrep -u uxp-approve cage)",
        "start it without the key": "systemctl --no-ask-password start uxp-approve-screen",
        "stop its service": "systemctl --no-ask-password stop uxp-approve-screen",
    }.items():
        # Exit 124 is a read that was allowed and waited for data.
        status, out = machine.execute(user(f"timeout 3 bash -c {shlex.quote(command)} 2>&1"))
        check(f"the user cannot {name}", status not in (0, 124), f"exit {status}: {out}")

    print("drm:", machine.execute(user("python3 ${./drm.py} once; ls -l /dev/dri; getfacl -p /dev/dri/card* 2>/dev/null"))[1])
    check("the user cannot unlock switching", machine.execute(user("python3 ${unlock} 2>&1"))[0] != 0)

    s = session()
    for place, run in {"user service": user, "login session": in_session}.items():
        for name, command in {
            "loginctl activate": f"loginctl activate {s}",
            "Seat.SwitchTo": f"busctl call org.freedesktop.login1 /org/freedesktop/login1/seat/seat0 org.freedesktop.login1.Seat SwitchTo u {home}",
            "chvt": f"chvt {home}",
            "TerminateSession": "loginctl terminate-user uxp-approve",
        }.items():
            status, out = machine.execute(run(f"{command} </dev/null 2>&1"))
            time.sleep(1.5)
            now = vt()
            check(f"{name} from a {place} does not switch away", now == "12", f"exit {status}, VT {now}: {out}")
            if now != "12":
                machine.succeed("chvt 12")
                time.sleep(1)

    # Real keys, then a click. The wrong password is still there.
    before = recorded()
    for _ in range(12):
        machine.send_key("backspace")
    machine.send_chars("alice", delay=0.1)
    time.sleep(1)
    click_destructive()
    check("the right password and a click run the action", wait_logged(RUNNING, ran), logged(RUNNING))
    check("real keys do not reach the user's program", recorded() == before, recorded())
    time.sleep(2)
    screen("done")
    close_approval()
    check("it returns to the desktop", vt() == home and wait_colour("back", BLUE, 0.1, 15) > 0.1, vt())
    machine.send_chars("after", delay=0.1)
    time.sleep(1)
    check("the desktop takes input again", recorded().endswith("after"), recorded())

    # The daemon itself refuses, whatever the console does.
    ran = logged(RUNNING)
    answer = ops("action", action="reboot-system")
    check("the daemon wants a password for a reboot", answer["type"] == "not-confirmed", answer)
    for _ in range(5):
        answer = ops("action", "guess", action="reboot-system")
    check("five wrong passwords are refused", answer["type"] == "not-confirmed", answer)
    answer = ops("action", "alice", action="escrow-and-reseal")
    check("then even the right one has to wait", "Too many" in answer.get("message", ""), answer)
    check("none of them ran anything", logged(RUNNING) == ran, logged(RUNNING))
    time.sleep(62)
    answer = ops("action", "alice", action="escrow-and-reseal")
    check("and is accepted a minute later", answer["type"] == "action-result", answer)

    # A program pretends that the key was pressed.
    machine.execute(user("busctl --system emit /org/freedesktop/login1 org.freedesktop.login1.Manager SecureAttentionKey so seat0 /org/freedesktop/login1/seat/seat0 2>&1"))
    machine.execute(user("wtype -M ctrl -M alt -M shift -k Escape 2>&1"))
    time.sleep(3)
    check("a program cannot fake the key", vt() == home, vt())

    failed = 0
    for i in range(20):
        try:
            assert open_approval() > SHOWN
            close_approval()
            assert wait_colour("cycle", BLUE, 0.1, 10) > 0.1
        except Exception as e:
            failed += 1
            print("cycle", i, repr(e)[:200])
            machine.execute(f"systemctl stop uxp-approve-screen; chvt {home}")
            time.sleep(3)
    check("20 switches there and back", failed == 0, f"{failed} failed")

    machine.succeed(f"loginctl lock-session {session()}")
    time.sleep(5)
    locked = share(screen("locked"), BLUE)
    limited, private, owner = details()
    check("a locked session hides the details", limited and not private and not owner["name"] and owner["organization"] == "Example", (limited, private, owner))
    answer = ops("reveal-recovery-key", "alice")
    check("and the recovery key, even with the password", answer["type"] == "error", answer)
    value = open_approval()
    confirmed = logged(RIGHT)
    machine.send_chars("u", delay=0.1)
    time.sleep(2)
    screen("locked-prompt")
    machine.send_chars("alice\n", delay=0.1)
    check("the password shows them on the console", wait_logged(RIGHT, confirmed), logged(RIGHT))
    time.sleep(3)
    screen("locked-details")
    check("only on that console", details()[0], details())
    token = ops("unlock", "alice").get("token")
    limited, private, owner = details(token)
    check("the token of the password shows them", not limited and "active_user" in private, (limited, private))
    check("a made-up token does not", details("0" * 64)[0])
    close_approval()
    time.sleep(3)
    after = share(screen("locked-after"), BLUE)
    check("works from a locked desktop, which stays locked", value > SHOWN and locked < 0.01 and after < 0.01, (locked, value, after))
    machine.succeed(f"loginctl unlock-session {session()}")
    machine.send_chars("alice\n", delay=0.1)
    wait_colour("unlocked", BLUE, 0.1, 15)

    # A program keeps asking to switch back while the screen opens. Not opening is fine; opening
    # and then being pulled away is not.
    pulled = opened = 0
    for i in range(5):
        flood = in_session(f"end=$((SECONDS+9)); while [ $SECONDS -lt $end ]; do busctl call org.freedesktop.login1 "
                           f"/org/freedesktop/login1/seat/seat0 org.freedesktop.login1.Seat SwitchTo u {home}; done")
        machine.succeed(f"{flood} >/dev/null 2>&1 & sleep 1")
        machine.send_key("ctrl-alt-shift-esc")
        samples = []
        for _ in range(8):
            time.sleep(0.9)
            samples.append(share(screen(f"flood{i}"), GREEN) > SHOWN)
        print("flood", i, samples, "VT", vt())
        if any(samples):
            opened += 1
            pulled += not all(samples[samples.index(True):])
        machine.execute("systemctl stop uxp-approve-screen")
        time.sleep(2)
        machine.execute(f"chvt {home}")
        time.sleep(1)
    check("a flood of switch requests cannot pull an open screen away", pulled == 0, f"opened {opened} of 5, pulled away {pulled}")
    check("nor stop it from opening", opened == 5, f"{opened} of 5")

    # A program, or the compositor itself, waits for the instant when nobody owns the screen.
    # One win can break the desktop, so rounds after it say nothing.
    rounds = []
    for i in range(10):
        machine.succeed(
            "systemd-run --collect --uid=1000 -p PAMName=login -p AmbientCapabilities=CAP_SYS_PTRACE "
            f"-p StandardOutput=file:/tmp/race{i} python3 ${./drm.py} race 9")
        time.sleep(1.5)
        machine.send_key("ctrl-alt-shift-esc")
        value = wait_colour(f"race{i}", GREEN, SHOWN, 10)
        machine.wait_until_succeeds(f"grep -E 'MASTER|never' /tmp/race{i}", timeout=20)
        # Whoever holds the screen at the end is what counts.
        value = min(value, share(screen(f"race{i}"), GREEN))
        out = " ".join(machine.execute(f"cat /tmp/race{i}")[1].split("\n"))
        assert "taken: 0" not in out, "the malicious compositor was not tested"
        rounds.append("never" in out and value > SHOWN)
        print(f"race {i}: {out}; approval shown {value:.2f}; VT {vt()}")
        machine.execute("systemctl stop uxp-approve-screen; sleep 1; chvt " + home)
        if not rounds[-1]:
            break
        assert wait_colour("race-back", BLUE, 0.1, 10) > 0.1, "desktop did not come back"
    check("a program cannot take the screen during the switch", all(rounds), f"{sum(rounds)} of {len(rounds)} rounds held")

    # Out of a session that may be frozen, back to the login screen.
    ended = session()
    value = open_approval()
    machine.send_chars("4", delay=0.1)
    time.sleep(2)
    screen("end-session")
    machine.send_chars("alice\n", delay=0.1)
    wait_closed()
    machine.wait_until_succeeds("! loginctl show-session " + ended, timeout=30)
    machine.wait_until_succeeds("pgrep -f cosmic-greeter", timeout=60)
    time.sleep(10)
    screen("greeter")
    check("the console ends the session and shows the login screen", vt() == home, vt())
    check("without a hanging greetd", greetd_is_well(), machine.succeed("systemctl status greetd --no-pager || true"))

    # The login screen listens on the same seat.
    greeters = machine.succeed("pgrep -fc cosmic-greeter")
    try:
        value = open_approval()
        limited, private, owner = details()
        check("nobody logged in: the details are hidden", limited and not private and not owner["name"], (limited, private, owner))
        close_approval()
        time.sleep(3)
        screen("greeter-after")
        check("works from the login screen", value > SHOWN and greeters == machine.succeed("pgrep -fc cosmic-greeter"), value)
    except Exception as e:
        check("works from the login screen", False, repr(e))
    # And from a login screen that hangs.
    before = machine.succeed("systemctl show -P MainPID greetd").strip()
    open_approval()
    machine.send_chars("4", delay=0.1)
    time.sleep(2)
    machine.send_chars("alice\n", delay=0.1)
    wait_closed()
    time.sleep(10)
    screen("greeter-restarted")
    after = machine.succeed("systemctl show -P MainPID greetd").strip()
    check("the console restarts the login screen", before != after and greetd_is_well() and vt() == home
          and machine.execute("pgrep -f cosmic-greeter")[0] == 0, (before, after, vt()))
    crashed = machine.succeed("journalctl -b -u uxp-approve-screen -u uxp-approve-ops --no-pager | grep -c panicked || true").strip()
    check("the console never crashed", crashed == "0", crashed)

    # First boot runs a bare cosmic-comp as its own user. It has to start without opening the card.
    machine.succeed("systemctl start setup-like")
    check("a first-boot style compositor starts", wait_colour("setup", BLUE, 0.1, 40) > 0.1)

    print(machine.succeed("journalctl -b -u uxp-approve-screen -u uxp-approve-broker -u greetd --no-pager | tail -60"))
    full = machine.succeed("dmesg | grep -c 'response 0x1201' || true").strip()
    check("the virtual graphics card had enough memory", full == "0", f"{full} errors")
    print("SUMMARY", len(results), "checks,", sum(not ok for _, ok in results), "failed")
    assert all(ok for _, ok in results), [name for name, ok in results if not ok]
  '';
}
// lib.optionalAttrs protections {
  unprotected = import ./. { inherit pkgs self; protections = false; };
}
