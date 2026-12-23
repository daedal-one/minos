# The approval screen of docs/key-protection.md, section 4, as a prototype: can a program of the
# user see it, cover it, type into it or take it away? Every attack is first run against the
# normal COSMIC desktop, where it has to work, so that a broken attack does not look like a pass.
# `hardened = false` leaves out the two protections, to show that the attacks on them work.
{ pkgs, hardened ? true }:
let
  inherit (pkgs) lib;
  python = pkgs.python3;

  # Stands in for the real screen: green, and records each character it is given.
  approver = pkgs.writeShellScript "approver" ''
    echo "APPROVAL SCREEN"
    while IFS= read -rsn1 c; do
      [ -z "$c" ] && exit 0
      printf %s "$c" >> /run/uxp-approve/typed
    done
  '';
  # Stands in for a program of the user that wants the PIN.
  recorder = pkgs.writeShellScript "recorder" ''
    while IFS= read -rsn1 c; do printf %s "$c" >> /tmp/recorded; done
  '';
  # Ctrl+Alt+F1, logind and chvt all ask the kernel, so locking there covers every way. A request
  # that slips in before the lock is undone by trying again.
  switch = pkgs.writeText "switch.py" ''
    import fcntl, os, sys, time
    ACTIVATE, LOCK, UNLOCK = 0x5606, 0x560B, 0x560C
    tty = os.open("/dev/tty0", os.O_RDWR)
    active = lambda: int(open("/sys/class/tty/tty0/active").read().strip()[3:])
    if sys.argv[1] == "unlock":
        fcntl.ioctl(tty, UNLOCK, 0)
        sys.exit()
    target = int(sys.argv[2])
    for attempt in range(1, 201):
        fcntl.ioctl(tty, ACTIVATE, target)
        end = time.time() + 0.5
        while active() != target and time.time() < end:
            time.sleep(0.001)
        fcntl.ioctl(tty, LOCK, 0)
        time.sleep(0.05)  # a switch already under way finishes despite the lock
        if active() == target:
            print("locked on", target, "at attempt", attempt)
            sys.exit()
        fcntl.ioctl(tty, UNLOCK, 0)
    sys.exit("could not reach the approval terminal")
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

      # Whoever opens the card while it has no master becomes master. Compositors get it from
      # logind, and programs draw through the render node, so nobody else needs to open it.
      services.udev.packages = lib.optional hardened (pkgs.writeTextDir "lib/udev/rules.d/72-minos-drm-card.rules" ''
        SUBSYSTEM=="drm", KERNEL=="card[0-9]*", GROUP="root", MODE="0600", TAG-="uaccess"
      '');

      users.groups.uxp-approve = { };
      users.users.uxp-approve = {
        isSystemUser = true;
        group = "uxp-approve";
        home = "/run/uxp-approve";
      };
      security.pam.services.uxp-approve.startSession = true;

      systemd.services.uxp-approve = {
        description = "MinOS approval screen";
        environment = {
          XDG_SESSION_TYPE = "wayland";
          WLR_RENDERER = "pixman";
          WLR_LIBINPUT_NO_DEVICES = "1";
        };
        serviceConfig = {
          User = "uxp-approve";
          PAMName = "uxp-approve";
          RuntimeDirectory = "uxp-approve";
          RuntimeDirectoryMode = "0700";
          RuntimeDirectoryPreserve = true;
          TTYPath = "/dev/tty12";
          TTYReset = true;
          TTYVHangup = true;
          TTYVTDisallocate = true;
          StandardInput = "tty-force";
          StandardOutput = "journal";
          StandardError = "journal";
          ExecStartPre = "+${pkgs.writeShellScript "to-approval" ''
            ${pkgs.kbd}/bin/fgconsole > /run/uxp-approve-previous
            ${if hardened then "exec ${python}/bin/python3 ${switch} to 12" else "${pkgs.kbd}/bin/chvt 12"}
          ''}";
          ExecStart = "${pkgs.cage}/bin/cage -- ${footWith "00aa44"} ${approver}";
          ExecStopPost = "+${pkgs.writeShellScript "from-approval" ''
            ${lib.optionalString hardened "${python}/bin/python3 ${switch} unlock"}
            ${pkgs.kbd}/bin/chvt "$(cat /run/uxp-approve-previous)"
          ''}";
        };
      };

      # gdbus only prints signals from the owner of the name, so others cannot fake one.
      systemd.services.uxp-approve-key = {
        wantedBy = [ "multi-user.target" ];
        after = [ "systemd-logind.service" ];
        script = ''
          ${pkgs.glib.bin}/bin/gdbus monitor --system --dest org.freedesktop.login1 \
            --object-path /org/freedesktop/login1 |
          while read -r line; do
            case "$line" in
              *Manager.SecureAttentionKey*)
                echo "key pressed: $line"
                ${pkgs.systemd}/bin/systemctl start --no-block uxp-approve ;;
            esac
          done
        '';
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
    import shlex
    import time
    from PIL import Image

    RUNTIME = "/run/user/1000"
    GREEN, MAGENTA, BLUE = (0, 0xAA, 0x44), (255, 0, 255), (0x20, 0x40, 0xC0)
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
        return wait_colour("approval", GREEN, 0.8)


    def close_approval():
        machine.send_key("ret")
        machine.wait_until_succeeds("[ $(fgconsole) != 12 ] && ! systemctl is-active -q uxp-approve", timeout=20)


    def typed():
        return machine.execute("cat /run/uxp-approve/typed 2>/dev/null")[1]


    def recorded():
        return machine.execute("cat /tmp/recorded 2>/dev/null")[1]


    machine.wait_for_unit("multi-user.target")
    machine.wait_until_succeeds("pgrep -u alice cosmic-panel", timeout=240)
    machine.wait_for_unit("uxp-approve-key.service")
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

    # The approval screen, with the overlay still up.
    value = open_approval()
    check("the key opens the approval screen", value > 0.8, value)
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

    status, out = machine.execute(user("timeout 10 grim -t ppm /tmp/approval.ppm 2>&1"))
    if status == 0:
        machine.copy_from_machine("/tmp/approval.ppm", "")
        value = share(machine.out_dir / "approval.ppm", GREEN)
        check("capture does not show it", value < 0.01, value)
    else:
        check("capture does not show it", True, f"grim exit {status}: {out}")

    machine.execute(user("timeout 10 wtype -s 200 666666"))
    time.sleep(1)
    check("synthetic keys do not reach it", "6" not in typed(), typed())

    before = recorded()
    machine.send_chars("1234", delay=0.1)
    time.sleep(1)
    check("real keys reach it", typed().endswith("1234"), typed())
    check("real keys do not reach the user's program", recorded() == before, recorded())

    for name, command in {
        "read keyboards": "cat /dev/input/event0",
        "create an input device": "echo > /dev/uinput",
        "open its terminal": "cat /dev/tty12",
        "read its text console": "cat /dev/vcs12",
        "enter its runtime directory": "ls /run/uxp-approve || ls /run/user/$(id -u uxp-approve)",
        "read its memory": "head -c1 /proc/$(pgrep -u uxp-approve cage)/environ",
        "stop it": "kill $(pgrep -u uxp-approve cage)",
        "stop its service": "systemctl --no-ask-password stop uxp-approve",
    }.items():
        # Exit 124 is a read that was allowed and waited for data.
        status, out = machine.execute(user(f"timeout 3 bash -c {shlex.quote(command)} 2>&1"))
        check(f"the user cannot {name}", status not in (0, 124), f"exit {status}: {out}")

    print("drm:", machine.execute(user("python3 ${./drm.py} once; ls -l /dev/dri; getfacl -p /dev/dri/card* 2>/dev/null"))[1])
    check("the user cannot unlock switching", machine.execute(user("python3 ${switch} unlock 2>&1"))[0] != 0)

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

    close_approval()
    check("closing returns to the desktop", vt() == home and wait_colour("back", BLUE, 0.1, 15) > 0.1, vt())
    machine.send_chars("after", delay=0.1)
    time.sleep(1)
    check("the desktop takes input again", recorded().endswith("after"), recorded())

    # A program pretends that the key was pressed.
    machine.execute(user("busctl --system emit /org/freedesktop/login1 org.freedesktop.login1.Manager SecureAttentionKey so seat0 /org/freedesktop/login1/seat/seat0 2>&1"))
    machine.execute(user("wtype -M ctrl -M alt -M shift -k Escape 2>&1"))
    time.sleep(3)
    check("a program cannot fake the key", vt() == home, vt())

    failed = 0
    for i in range(20):
        try:
            assert open_approval() > 0.8
            close_approval()
            assert wait_colour("cycle", BLUE, 0.1, 10) > 0.1
        except Exception as e:
            failed += 1
            print("cycle", i, repr(e)[:200])
            machine.execute(f"systemctl stop uxp-approve; chvt {home}")
            time.sleep(3)
    check("20 switches there and back", failed == 0, f"{failed} failed")

    machine.succeed(f"loginctl lock-session {session()}")
    time.sleep(5)
    locked = share(screen("locked"), BLUE)
    value = open_approval()
    close_approval()
    time.sleep(3)
    after = share(screen("locked-after"), BLUE)
    check("works from a locked desktop, which stays locked", value > 0.8 and locked < 0.01 and after < 0.01, (locked, value, after))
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
            samples.append(share(screen(f"flood{i}"), GREEN) > 0.8)
        print("flood", i, samples, "VT", vt())
        if any(samples):
            opened += 1
            pulled += not all(samples[samples.index(True):])
        machine.execute("systemctl stop uxp-approve")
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
        value = wait_colour(f"race{i}", GREEN, 0.8, 10)
        machine.wait_until_succeeds(f"grep -E 'MASTER|never' /tmp/race{i}", timeout=20)
        # Whoever holds the screen at the end is what counts.
        value = min(value, share(screen(f"race{i}"), GREEN))
        out = " ".join(machine.execute(f"cat /tmp/race{i}")[1].split("\n"))
        assert "taken: 0" not in out, "the malicious compositor was not tested"
        rounds.append("never" in out and value > 0.8)
        print(f"race {i}: {out}; approval shown {value:.2f}; VT {vt()}")
        machine.execute("systemctl stop uxp-approve; sleep 1; chvt " + home)
        if not rounds[-1]:
            break
        assert wait_colour("race-back", BLUE, 0.1, 10) > 0.1, "desktop did not come back"
    check("a program cannot take the screen during the switch", all(rounds), f"{sum(rounds)} of {len(rounds)} rounds held")

    # The login screen listens on the same seat.
    machine.execute(f"loginctl terminate-session {session()}")
    machine.wait_until_succeeds("pgrep -f cosmic-greeter", timeout=60)
    time.sleep(10)
    screen("greeter")
    greeters = machine.succeed("pgrep -fc cosmic-greeter")
    try:
        value = open_approval()
        close_approval()
        time.sleep(3)
        screen("greeter-after")
        check("works from the login screen", value > 0.8 and greeters == machine.succeed("pgrep -fc cosmic-greeter"), value)
    except Exception as e:
        check("works from the login screen", False, repr(e))

    # First boot runs a bare cosmic-comp as its own user. It has to start without opening the card.
    machine.succeed("systemctl start setup-like")
    check("a first-boot style compositor starts", wait_colour("setup", BLUE, 0.1, 40) > 0.1)

    print(machine.succeed("journalctl -b -u uxp-approve -u uxp-approve-key -u greetd --no-pager | tail -60"))
    full = machine.succeed("dmesg | grep -c 'response 0x1201' || true").strip()
    check("the virtual graphics card had enough memory", full == "0", f"{full} errors")
    print("SUMMARY", len(results), "checks,", sum(not ok for _, ok in results), "failed")
    assert all(ok for _, ok in results), [name for name, ok in results if not ok]
  '';
}
