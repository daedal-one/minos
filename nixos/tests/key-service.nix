# The key service of docs/key-protection.md, section 3, with a TPM and the real dialog for the PIN:
# can a program of the user, a copied disk or another system get at the keys?
#
# This machine boots without Secure Boot, so that has to be refused first. After that the test
# shows the service the two firmware flags it looks for. nixos/tests/minos-update.nix runs it on an
# installed system where Secure Boot really is on.
{ pkgs, self }:
let
  python = pkgs.python3;
  # As the caller's user: sends each argument to the service, prints the answers.
  call = pkgs.writeText "call.py" ''
    import socket, sys
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/uxp-key/key.sock")
    f = s.makefile("rw")
    for request in sys.argv[1:]:
        f.write(request + "\n")
        f.flush()
        print(f.readline().strip())
  '';
in
pkgs.testers.nixosTest {
  name = "key-service";
  skipTypeCheck = true;

  nodes.machine =
    { ... }:
    {
      imports = [ self.nixosModules.default ];
      minos.approvalScreen.enable = true;
      minos.keyService = {
        enable = true;
        agentUid = 890;
      };
      fonts.packages = [ pkgs.dejavu_fonts ];
      hardware.graphics.enable = true;

      virtualisation = {
        useEFIBoot = true;
        tpm.enable = true;
        memorySize = 2048;
        cores = 2;
        qemu.options = [ "-vga none -device virtio-gpu-pci" ];
      };

      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        password = "alice";
        extraGroups = [ "wheel" "video" "audio" "networkmanager" ];
      };
      # Stands in for the UXP agent.
      users.groups.agent = { };
      users.users.agent = {
        isSystemUser = true;
        uid = 890;
        group = "agent";
      };
      services.getty.autologinUser = "alice";
      environment.systemPackages = [ python pkgs.tpm2-tools pkgs.kbd ];

      # The dialog that uxp-consent-agent opens in a desktop session, without the desktop.
      systemd.services.pin-dialog = {
        environment = {
          XDG_SESSION_TYPE = "wayland";
          WLR_RENDERER = "pixman";
        };
        serviceConfig = {
          User = "alice";
          PAMName = "login";
          TTYPath = "/dev/tty8";
          StandardInput = "tty-force";
          StandardOutput = "journal";
          StandardError = "journal";
          ExecStartPre = "+${pkgs.kbd}/bin/chvt 8";
          ExecStart = "${pkgs.cage}/bin/cage -- ${self.packages.${pkgs.stdenv.hostPlatform.system}.uxp-approve}/bin/uxp-consent-dialog";
        };
      };
    };

  testScript = ''
    import base64
    import json
    import shlex
    import time

    results = []


    def check(name, ok, detail=""):
        results.append((name, ok))
        print(f"RESULT {'pass' if ok else 'FAIL'}: {name} {str(detail).strip()[:300]}")


    def b64(data):
        return base64.b64encode(data).decode()


    def call(who, *requests):
        lines = " ".join(shlex.quote(json.dumps(r)) for r in requests)
        out = machine.succeed(f"runuser -u {who} -- python3 ${call} {lines}")
        return [json.loads(l) for l in out.splitlines()]


    def status():
        return call("alice", {"operation": "status"})[0]


    def wait_unlocked(expected):
        for _ in range(30):
            if status().get("unlocked") == expected:
                return True
            time.sleep(1)
        return False


    TLS = {"operation": "tls-sign", "uid": 1000, "side": "client", "handshake_hash": b64(bytes(32))}


    def start_approval(name, who, request):
        """Asks in the background; the answer goes to a file."""
        machine.succeed(f"systemd-run --collect --unit=ask-{name} --uid={who} -p StandardOutput=file:/tmp/ask-{name} "
                        "/run/current-system/sw/bin/python3 ${call} " + shlex.quote(json.dumps(request)))
        time.sleep(1)


    shots = 0


    def type_in_dialog(*entries):
        global shots
        machine.succeed("systemctl start pin-dialog")
        time.sleep(6)
        for entry in entries:
            machine.send_chars(entry + "\n", delay=0.05)
            time.sleep(4)
            shots += 1
            machine.screenshot(f"{shots:02}")


    def close_dialog():
        machine.succeed("systemctl stop pin-dialog", "chvt 1")


    def answer(name):
        return json.loads(machine.wait_until_succeeds(f"grep . /tmp/ask-{name}", timeout=30))


    machine.wait_for_unit("multi-user.target")
    machine.wait_for_unit("uxp-approve-broker.service")
    machine.wait_until_succeeds("journalctl -u uxp-keyd | grep -q 'Secure Boot is off'", timeout=60)
    check("it does not start without Secure Boot", machine.execute("test -e /run/uxp-key/key.sock")[0] != 0)

    # Firmware that says Secure Boot is on, for this service only.
    guid = "8be4df61-93ca-11d2-aa0d-00e098032b8c"
    machine.succeed(
        "mkdir -p /run/fake-efivars /run/systemd/system/uxp-keyd.service.d",
        rf"printf '\6\0\0\0\1' > /run/fake-efivars/SecureBoot-{guid}",
        rf"printf '\6\0\0\0\0' > /run/fake-efivars/SetupMode-{guid}",
        "printf '[Service]\nBindReadOnlyPaths=/run/fake-efivars:/sys/firmware/efi/efivars\n' "
        "> /run/systemd/system/uxp-keyd.service.d/fake.conf",
        "systemctl daemon-reload && systemctl restart uxp-keyd",
    )
    machine.wait_for_file("/run/uxp-key/key.sock")
    check("the user's login unlocks the device key", wait_unlocked(True), status())
    print(machine.succeed("journalctl -b -u uxp-keyd --no-pager | tail -5; systemd-analyze security uxp-keyd --no-pager | tail -1"))

    # Who may do what.
    signature = call("agent", TLS)[0]
    check("the agent gets a signature", len(base64.b64decode(signature.get("signature", ""))) == 3309, signature)
    for who in ["alice", "root"]:
        check(f"{who} does not", call(who, TLS)[0].get("error") == "denied")
    refused = call("agent", {**TLS, "handshake_hash": b64(b"any message the caller likes")})[0]
    check("the agent cannot have anything else signed", refused.get("error") == "refused", refused)
    wrong = call("alice", {"operation": "login", "secret": b64(bytes(32))})[0]
    check("another login secret does not work", wrong.get("error") == "wrong-login", wrong)

    for name, command in {
        "read the files": "ls /var/lib/uxp-key/",
        "read its memory": "head -c1 /proc/$(pgrep -x uxp-keyd -u uxp-key)/environ",
        "attach to it": "cat /proc/$(pgrep -x uxp-keyd -u uxp-key)/maps",
        "stop it": "kill $(pgrep -x uxp-keyd -u uxp-key)",
        "open the TPM": "head -c0 /dev/tpmrm0 && exec 3<>/dev/tpmrm0",
        "ask on the approval screen itself": "python3 -c 'import socket; socket.socket(socket.AF_UNIX).connect(\"/run/uxp-approve/request.sock\")'",
    }.items():
        code, out = machine.execute(f"runuser -u alice -- bash -c {shlex.quote(command)} 2>&1")
        check(f"a program of the user cannot {name}", code != 0, out)
    main = machine.succeed("systemctl show -P MainPID uxp-keyd").strip()
    memory = machine.succeed(f"grep -E 'VmLck|VmSwap' /proc/{main}/status")
    check("its memory is locked", "VmLck:\t       0 kB" not in memory, memory)

    # The PIN.
    start_approval("set", "alice", {"operation": "set-pin"})
    # First an easy PIN, then a good one twice.
    type_in_dialog("123456", "123456", "482915", "482915")
    check("the user sets a PIN in the dialog", answer("set") == {"ok": True}, answer("set"))
    check("that makes an admin key", bool(status()["admin_key"]) and status()["admin_key"] != status()["device_key"])
    close_dialog()

    # A change to the fabric: withdraw a permission. CBOR written out by hand, as `log-body` in the
    # specification: fabric, prev, height, time and the operation, number 7 with `refs` and `prune_after`.
    entry = (b"\xa5\x01\x50" + bytes(16) + b"\x02\x80\x03\x01\x04\x01"
             + b"\x05\x82\x07\xa2\x01\x81\x50" + bytes(16) + b"\x02\x01")
    sign = {"operation": "log-sign", "uid": 1000, "entry": b64(entry), "log": []}
    check("the user's programs cannot ask for a change", call("alice", sign)[0].get("error") == "denied")
    start_approval("change", "agent", sign)
    type_in_dialog("111112", "482915")
    check("a change is signed after a wrong and the right PIN", "entry" in answer("change"), answer("change"))
    close_dialog()

    # Logging out and in.
    machine.succeed("systemctl stop user@1000")
    check("logging out locks the keys", wait_unlocked(False))
    check("and the agent gets no signature then", call("agent", TLS)[0].get("error") == "locked")
    key = status()["device_key"]
    machine.succeed("systemctl start user@1000")
    check("logging in brings the same key back", wait_unlocked(True) and status()["device_key"] == key)

    # A restart, and the disk as someone else would see it.
    machine.succeed("systemctl restart uxp-keyd")
    machine.wait_for_file("/run/uxp-key/key.sock")
    check("a restarted service is unlocked again by itself", wait_unlocked(True) and status()["device_key"] == key)
    mode = machine.succeed("stat -c %a%U /var/lib/uxp-key /var/lib/uxp-key/1000/admin").split()
    check("only the service can read its files", mode == ["700uxp-key", "600uxp-key"], mode)

    # Guessing. The TPM counts, so a program that copies the files and asks it directly gets no
    # further than the dialog does.
    limits = machine.succeed("tpm2_getcap properties-variable | grep -E 'lockoutAuthSet|MAX_AUTH_FAIL|LOCKOUT_INTERVAL|LOCKOUT_COUNTER'")
    print(limits)
    check("the TPM limits wrong PINs", "MAX_AUTH_FAIL: 0xA" in limits and "LOCKOUT_INTERVAL: 0x1C20" in limits, limits)
    # The TPM itself has to refuse: 0x98e is a failed authorization.
    code, out = machine.execute("TPM2TOOLS_TCTI=device:/dev/tpmrm0 tpm2_dictionarylockout --clear-lockout 2>&1")
    check("not even root can reset the count", code != 0 and "0x0000098e" in out, out)
    start_approval("guess", "agent", sign)
    type_in_dialog(*(f"30000{n}" for n in range(9)), "300010")
    check("after ten wrong PINs the request ends", answer("guess").get("error") == "user-refused", answer("guess"))
    close_dialog()
    start_approval("late", "agent", sign)
    type_in_dialog("482915")
    check("then not even the right PIN works", answer("late").get("error") == "user-refused", answer("late"))
    close_dialog()
    check("the device key still works", "signature" in call("agent", TLS)[0])
    machine.succeed("systemctl stop user@1000; systemctl start user@1000")
    check("and can still be unlocked", wait_unlocked(True))

    # Another system was started: PCR 7 is different.
    machine.succeed("tpm2_pcrextend 7:sha256=" + "11" * 32, "systemctl stop user@1000", "systemctl start user@1000")
    time.sleep(8)
    now = status()
    check("the TPM gives another system nothing", now.get("unlocked") is False, now)
    print(machine.succeed("journalctl -b -u uxp-keyd --no-pager | tail -5"))
    history = call("alice", {"operation": "history"})[0]["history"]
    print(json.dumps(history, indent=1))
    check("the user can read what was signed", [h["operation"] for h in history][:2] == ["set-pin", "log-sign"])

    failed = [name for name, ok in results if not ok]
    print(f"SUMMARY {len(results) - len(failed)} of {len(results)} passed; failed: {failed}")
    assert not failed
  '';
}
