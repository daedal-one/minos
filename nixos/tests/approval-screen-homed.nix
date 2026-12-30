# The Fleet Diagnostic & Recovery Console with an encrypted systemd-homed account, as on an installed
# machine, while nobody is logged in: it has to find the account and check its password although the
# home is still locked. approval-screen has the rest, with an ordinary account.
{ pkgs, self }:
let
  inherit (pkgs) lib;
  # Sends one request to the daemon of the console and prints the answer.
  ops = pkgs.writeText "ops.py" ''
    import socket, sys
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(60)
    s.connect("/run/uxp-approve/ops.sock")
    s.sendall(sys.argv[1].encode() + b"\n")
    print(s.makefile().readline())
  '';
in
pkgs.testers.nixosTest {
  name = "approval-screen-homed";
  skipTypeCheck = true;

  nodes.machine = {
    imports = [ self.nixosModules.default ];
    minos.approvalScreen.enable = true;
    hardware.graphics.enable = true;
    fonts.packages = [ pkgs.dejavu_fonts ];
    # As nixos/modules/bare-metal.nix.
    services.homed.enable = true;
    services.homed.settings.Home = {
      DefaultStorage = "luks";
      DefaultFileSystemType = "ext4";
    };
    security.loginDefs.settings = {
      UID_MAX = lib.mkForce 60513;
      GID_MAX = lib.mkForce 60513;
    };
    environment.systemPackages = [ pkgs.openssl pkgs.python3 pkgs.kbd ];
    virtualisation.memorySize = 2048;
    virtualisation.cores = 2;
    virtualisation.diskSize = 4096;
    virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
  };

  testScript = ''
    import json
    import shlex
    import time

    WRONG, RIGHT = "ada did not confirm", "ada confirmed with their password"


    def ops(op, password=None, **more):
        """Asks the daemon as the console does."""
        if password is not None:
            more["confirmation"] = {"user": "", "password": password}
        return json.loads(machine.succeed(
            "setpriv --reuid uxp-approve --regid uxp-approve --clear-groups python3 ${ops} "
            + shlex.quote(json.dumps({"op": op, **more}))))


    def confirm_as():
        return ops("snapshot")["diagnostics"]["confirm_as"]


    def wait_logged(text):
        machine.wait_until_succeeds(f"journalctl -b -u uxp-approve-ops --no-pager | grep -F {shlex.quote(text)}", timeout=45)


    def home_state():
        return machine.succeed("homectl inspect ada | sed -n 's/^ *State: *//p'").strip()


    machine.wait_for_unit("multi-user.target")
    machine.wait_for_unit("systemd-homed.service")
    machine.wait_for_unit("uxp-approve-ops.service")

    with subtest("without an account there is nothing to ask for"):
        assert confirm_as() == {"kind": "no-account-yet"}, confirm_as()
        assert ops("unlock")["type"] != "not-confirmed"

    pw_hash = machine.succeed("printf 'secret123\n' | openssl passwd -6 -stdin").strip()
    identity = {
        "userName": "ada",
        "disposition": "regular",
        "storage": "luks",
        "fileSystemType": "ext4",
        "diskSize": 512 * 1024 * 1024,
        "privileged": {"hashedPassword": [pw_hash]},
        "secret": {"password": ["secret123"]},
    }
    machine.succeed("homectl create --identity=- <<'EOF'\n" + json.dumps(identity) + "\nEOF")
    print("home:", home_state())

    with subtest("the encrypted account is found while nobody is logged in"):
        assert machine.succeed("loginctl list-sessions --no-legend").strip() == ""
        assert "inactive" in home_state(), home_state()
        # The limited view does not say whose account it is.
        assert confirm_as() == {"kind": "account", "name": ""}, confirm_as()
        assert ops("snapshot")["diagnostics"]["limited"]

    with subtest("wrong passwords are refused, and counted"):
        assert ops("unlock")["type"] == "not-confirmed"
        for _ in range(5):
            answer = ops("unlock", "guess")
            assert answer["type"] == "not-confirmed" and "Wrong password" in answer["message"], answer
        answer = ops("unlock", "secret123")
        assert "Too many" in answer["message"], answer
        machine.execute("systemctl restart uxp-approve-ops")  # instead of waiting a minute
        machine.wait_until_succeeds("test -S /run/uxp-approve/ops.sock")

    with subtest("the password opens the details, and the home stays locked"):
        start = time.monotonic()
        answer = ops("unlock", "secret123")
        print(f"checked in {time.monotonic() - start:.1f} s")
        assert answer.get("token"), {k: v for k, v in answer.items() if k != "token"}
        assert not ops("snapshot", token=answer["token"])["diagnostics"]["limited"]
        machine.wait_until_succeeds("homectl inspect ada | grep -E 'State: *inactive'", timeout=30)
        machine.fail("mountpoint -q /home/ada")

    with subtest("the same on the console itself"):
        machine.execute("systemctl restart uxp-approve-ops; journalctl --rotate; journalctl --vacuum-time=1s")
        machine.wait_until_succeeds("test -S /run/uxp-approve/ops.sock")
        machine.send_key("ctrl-alt-shift-esc")
        machine.wait_until_succeeds("[ $(fgconsole) = 12 ]", timeout=20)
        time.sleep(8)
        machine.screenshot("1-console")
        machine.send_chars("u", delay=0.1)
        time.sleep(2)
        machine.screenshot("2-prompt")
        machine.send_chars("wrong\n", delay=0.1)
        wait_logged(WRONG)
        time.sleep(1)
        machine.screenshot("3-wrong")
        machine.send_key("ctrl-a")
        for _ in range(8):
            machine.send_key("backspace")
        machine.send_chars("secret123\n", delay=0.1)
        wait_logged(RIGHT)
        time.sleep(3)
        machine.screenshot("4-details")
        machine.send_key("esc")
        machine.wait_until_succeeds("[ $(fgconsole) != 12 ]", timeout=20)

    with subtest("logging in still works afterwards"):
        machine.succeed("chvt 1")
        machine.wait_until_tty_matches("1", "login: ")
        machine.send_chars("ada\n")
        machine.wait_until_tty_matches("1", "Password: ")
        machine.send_chars("secret123\n")
        machine.wait_until_succeeds("mountpoint -q /home/ada", timeout=60)
  '';
}
