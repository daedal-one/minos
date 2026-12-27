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

  testScript = ''
    import json
    import shlex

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
        start_cosmic = machine.succeed("ls /nix/store/*-cosmic-session-*/bin/start-cosmic | head -n1").strip()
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
        desktop_path = machine.succeed(
            "ls /nix/store/*-minos-agentshell-wayland-session/share/wayland-sessions/minos-agentshell.desktop | head -n1"
        ).strip()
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
  '' + trial.denials;
}
