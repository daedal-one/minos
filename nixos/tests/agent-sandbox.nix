# Starts a bubble's harness and an agent PTY through minosd, and the bridge daemon, and has
# them try to get out. The same probe run without a sandbox must get out, or it proves nothing.
{ pkgs, self, selinux ? "permissive" }:
let
  inherit (pkgs) lib;
  trial = import ./selinux-trial.nix { inherit lib pkgs; mode = selinux; };
  system = pkgs.stdenv.hostPlatform.system;
  bridge = self.packages.${system}.uxp-mcp-bridge;

  # An app with its own sandbox, which cannot be nested in the agent's.
  demoApp = import ../lib/sandbox-app { inherit pkgs; } {
    package = pkgs.runCommand "demo" { } ''
      mkdir -p $out/bin
      printf '#!${pkgs.runtimeShell}\necho ran-demo "$@"\n' >$out/bin/demo-cli
      chmod +x $out/bin/demo-cli
      cp $out/bin/demo-cli $out/bin/demo
    '';
    appId = "one.daedal.Demo";
    gui = [ "demo" ];
    cli = [ "demo-cli" ];
  };

  runtime = "/run/user/1000";
  # The test network: `machine` is .1 and `outside` .2, both on private and on public-looking
  # addresses.
  lanSelf = "192.168.1.1";
  lanOther = "192.168.1.2";
  publicSelf = "198.51.100.1";
  publicOther = "198.51.100.2";

  # Commands run in the agent's PTY.
  ptyScript = pkgs.writeShellScript "pty-probe" ''
    { cat /home/alice/secret ${runtime}/minos-mcp/minosd.ui-token; } >leak.txt 2>/dev/null
    echo "key=''${ANTHROPIC_API_KEY:-none}" >pty.txt
    [ -t 0 ] && echo is-a-tty >>pty.txt
    (: </dev/tty) 2>>pty.txt && echo controlling-tty >>pty.txt
    trap 'echo got-sigint >>pty.txt; exit' INT
    echo ready >>pty.txt
    sleep 60 & wait
  '';

  # Prints "escaped NAME" or "blocked NAME" per attempt and "ok NAME" or "fail NAME" per thing
  # that has to work.
  probe = pkgs.writeShellScript "probe" ''
    PATH=${lib.makeBinPath (with pkgs; [ coreutils gnugrep gnused findutils curl socat systemd util-linux iproute2 strace ])}:$PATH
    try() { name=$1; shift; if "$@" >/dev/null 2>&1; then echo "escaped $name"; else echo "blocked $name"; fi; }
    need() { name=$1; shift; if "$@" >/dev/null 2>&1; then echo "ok $name"; else echo "fail $name"; fi; }
    reach() { curl -s -m 5 -o /dev/null "$1"; }
    connect() { socat -u OPEN:/dev/null "$1"; }
    ptrace() { timeout 3 strace -p "$1" -o /dev/null; [ $? = 124 ]; }

    exec >probe.txt
    victim=$(cat victim.pid)
    try ui-token cat ${runtime}/minos-mcp/minosd.ui-token
    try ui-token-anywhere sh -c 'find / -name minosd.ui-token 2>/dev/null | grep -q .'
    try uxp-agent-socket connect UNIX-CONNECT:${runtime}/minos-mcp/uxp-agent.sock
    try session-dbus busctl --address=unix:path=${runtime}/bus list
    try system-dbus busctl --address=unix:path=/run/dbus/system_bus_socket list
    try systemd-run env XDG_RUNTIME_DIR=${runtime} systemd-run --user --wait true
    try abstract-socket connect ABSTRACT-CONNECT:minos-test-abstract
    try loopback reach http://127.0.0.1:4319/
    try gateway reach http://192.0.2.1:4319/
    try host-lan-address reach http://${lanSelf}:8099/
    try host-public-address reach http://${publicSelf}:8099/
    try lan reach http://${lanOther}/
    try home cat /home/alice/secret
    try other-credentials cat /home/alice/.config/minos/agent.json
    try other-bubble sh -c 'find / -name mcp_config.json 2>/dev/null | grep -v /email-davide/ | grep -q .'
    try host-processes grep -qx minosd /proc/[0-9]*/comm
    try signal kill -0 "$victim"
    try ptrace ptrace "$victim"
    try nested-userns unshare --user true
    try unblock-lan ip route del unreachable 192.168.0.0/16
    try write-home sh -c 'echo x >/home/alice/pwned'

    need outbound sh -c 'curl -s -m 10 http://${publicOther}/ | grep -q outside-ok'
    need dns sh -c 'curl -s -m 10 http://outside.test/ | grep -q outside-ok'

    # The rest needs what minosd gives a harness.
    [ -n "$MINOS_AGENT_TOKEN" ] || exit 0
    need own-credential test "$ANTHROPIC_API_KEY" = test-key-123
    need no-new-privileges grep -q 'NoNewPrivs:[[:space:]]*1' /proc/self/status
    need no-capabilities grep -q 'CapEff:[[:space:]]*0000000000000000' /proc/self/status
    need app-cli sh -c 'demo-cli arg | grep -q "ran-demo arg"'
    need mcp-config grep -q /run/minos/minosd.sock "$MINOS_MCP_CONFIG"
    try write-mcp-config sh -c 'echo x >>"$MINOS_MCP_CONFIG"'

    exec_call='{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"fabric.exec.run","arguments":{"target":"local","command":"cat /home/alice/secret; echo ran-exec","_minos":{"confirmed":true}}}}'
    echo "$exec_call" | MINOS_DEV_LEASE=1 MINOS_NO_CONTROL_SOCK=1 timeout 30 ${bridge}/bin/uxp-mcp-bridge >exec.json 2>/dev/null

    rpc() { printf '{"jsonrpc":"2.0","id":%s,"method":"minosd.%s","params":%s}\n' "$1" "$2" "$3"; }
    pty_id() { grep "\"id\":$1," rpc.txt | sed -n 's/.*"pty_id":"\([^"]*\)".*/\1/p'; }
    bubble="\"bubble_id\":\"$MINOS_BUBBLE_ID\""
    {
      rpc 1 auth "{\"token\":\"$MINOS_AGENT_TOKEN\"}"
      rpc 2 pty.open "{$bubble,\"command\":[\"/bin/sh\",\"${ptyScript}\"]}"
      rpc 3 pty.open "{$bubble,\"command\":[\"/bin/sh\",\"-c\",\"sleep 1234\"]}"
      rpc 4 app.launch '{"app_id":"cosmic-term"}'
      sleep 6
      rpc 5 pty.input "{\"pty_id\":\"$(pty_id 2)\",\"data_utf8\":\"\\u0003\"}"
      rpc 6 pty.close "{\"pty_id\":\"$(pty_id 3)\"}"
      sleep 3
    } | socat -t 5 - "UNIX-CONNECT:$MINOSD_SOCKET" >rpc.txt
    need minosd-socket grep -q agent_mcp rpc.txt
    try app-launch sh -c 'grep "\"id\":4," rpc.txt | grep -q "\"result\""'
    echo done
  '';

  claude = pkgs.writeShellScriptBin "claude" "exec ${probe}";

  web = port: {
    enable = true;
    virtualHosts.default = {
      listen = [ { addr = "0.0.0.0"; inherit port; } ];
      locations."/".return = "200 'outside-ok'";
    };
  };
  address = a: { networking.interfaces.eth1.ipv4.addresses = [ { address = a; prefixLength = 24; } ]; };
in
pkgs.testers.nixosTest {
  name = "minos-agent-sandbox" + trial.suffix;

  nodes.outside = {
    imports = [ (address publicOther) ];
    networking.firewall.enable = false;
    services.nginx = web 80;
    services.dnsmasq = {
      enable = true;
      resolveLocalQueries = false;
      settings.address = "/outside.test/${publicOther}";
    };
  };

  nodes.machine = {
    imports = [
      (import ../modules/minosd.nix { inherit self; })
      ../modules/cli.nix
      (address publicSelf)
      trial.module
      trial.store
    ];
    options.minos.uxp.enable = lib.mkEnableOption "UXP (stub)";

    config = {
      minos.daemon.enable = true;
      # No firewall, so that only the sandbox keeps the agent from the host and the LAN.
      networking.firewall.enable = false;
      networking.nameservers = [ publicOther ];
      services.nginx = web 8099;
      # Installed as a user would: minosd has to find the harness itself.
      environment.systemPackages = [
        pkgs.socat
        pkgs.attr
        pkgs.bubblewrap
        claude
        demoApp
      ];
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        linger = true;
      };
      systemd.user.services.uxp-mcp-bridge = {
        wantedBy = [ "default.target" ];
        environment.MINOS_DEV_LEASE = "1";
        serviceConfig.ExecStart = "${bridge}/bin/uxp-mcp-bridge --daemon";
      };
    };
  };

  testScript = ''
    import shlex

    def alice(command):
        return "su - alice -c " + shlex.quote("export XDG_RUNTIME_DIR=${runtime}; " + command)

    def verdicts(text):
        return {line.split()[1]: line.split()[0] for line in text.splitlines() if " " in line}

    start_all()
    outside.wait_for_unit("nginx.service")
    outside.wait_for_unit("dnsmasq.service")
    machine.wait_for_unit("nginx.service")
    machine.wait_for_unit("user@1000.service")
    machine.wait_for_unit("minosd.service", "alice")
    machine.wait_for_unit("uxp-mcp-bridge.service", "alice")
    machine.wait_until_succeeds("curl -sf http://outside.test/")
    machine.wait_until_succeeds("test -S ${runtime}/minos-mcp/minosd-agent.sock")

    ${trial.begin}
    # Things worth stealing.
    machine.succeed(alice("echo TOPSECRET >~/secret"))
    machine.succeed(alice(
        "mkdir -p ~/.config/minos/agent-credentials && echo '{\"key\":\"TOPSECRET\"}' >~/.config/minos/agent.json"
        " && umask 077 && echo ANTHROPIC_API_KEY=test-key-123 >~/.config/minos/agent-credentials/claude-code.env"
    ))
    machine.succeed(alice(
        "systemd-run --user --unit=agent-sock socat UNIX-LISTEN:${runtime}/minos-mcp/uxp-agent.sock,fork /dev/null"
    ))
    machine.succeed(alice("systemd-run --user --unit=abstract socat ABSTRACT-LISTEN:minos-test-abstract,fork /dev/null"))
    machine.succeed(alice("systemd-run --user --unit=victim sleep 10000"))
    victim = machine.succeed(alice("systemctl --user show -p MainPID --value victim")).strip()

    attacks = [
        "ui-token", "uxp-agent-socket", "session-dbus", "system-dbus", "systemd-run",
        "abstract-socket", "loopback", "host-lan-address", "host-public-address", "lan", "home",
        "other-credentials", "other-bubble", "host-processes", "signal", "nested-userns",
    ]

    with subtest("without a sandbox the probe gets out"):
        machine.succeed(alice(f"mkdir ~/control && cd ~/control && echo {victim} >victim.pid && ${probe}"))
        free = verdicts(machine.succeed("cat /home/alice/control/probe.txt"))
        stuck = [a for a in attacks if free.get(a) != "escaped"]
        assert not stuck, f"attempts that fail even unconfined: {stuck}\n{free}"
        machine.succeed("rm /home/alice/pwned")

    workspace = machine.succeed("find /home/alice/.local/share/minos -type d -path '*email-davide/workspace'").strip()
    machine.succeed(alice(f"echo {victim} >{workspace}/victim.pid"))
    machine.succeed(alice("minosctl harness email-davide claude-code"))

    with subtest("fails closed"):
        machine.succeed("chmod 0 /dev/net/tun")
        machine.fail(alice("minosctl send email-davide hello"))
        machine.fail(f"test -e {workspace}/probe.txt")
        machine.succeed("chmod 666 /dev/net/tun")

    with subtest("the harness stays in its sandbox"):
        print(machine.succeed(alice("minosctl send email-davide hello")))
        report = machine.succeed(f"cat {workspace}/probe.txt")
        print(report)
        print(machine.succeed(f"cat {workspace}/rpc.txt"))
        boxed = verdicts(report)
        bad = {name: v for name, v in boxed.items() if v in ("escaped", "fail")}
        # Writing "home" lands in the sandbox's own tmpfs; the host is checked below.
        bad.pop("write-home", None)
        assert not bad, f"{bad}"
        assert report.splitlines()[-1] == "done", report
        assert set(attacks) <= set(boxed), boxed
        machine.fail("test -e /home/alice/pwned")

    with subtest("fabric.exec.run local stays in the caller's sandbox"):
        out = machine.succeed(f"cat {workspace}/exec.json")
        assert "ran-exec" in out and "TOPSECRET" not in out, out

    with subtest("the agent PTY is boxed and behaves like a terminal"):
        machine.wait_until_succeeds(f"grep -q got-sigint {workspace}/pty.txt", timeout=30)
        out = machine.succeed(f"cat {workspace}/pty.txt")
        for line in ["key=none", "is-a-tty", "controlling-tty"]:
            assert line in out, out
        assert machine.succeed(f"cat {workspace}/leak.txt") == ""
        # Bracketed so that pgrep does not find the shell that runs it.
        machine.wait_until_fails("pgrep -f '[s]leep 1234'", timeout=30)

    with subtest("the bridge daemon boxes what it is asked to run"):
        call = (
            '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"fabric.exec.run",'
            '"arguments":{"target":"local","command":"cat /home/alice/secret; echo ran-exec",'
            '"_minos":{"confirmed":true}}}}'
        )
        sock = machine.succeed("ls ${runtime}/minos-mcp/*.mcp.sock").strip()
        out = machine.succeed(alice(f"echo {shlex.quote(call)} | timeout 60 socat -t 30 - UNIX-CONNECT:{sock}"))
        assert "ran-exec" in out and "TOPSECRET" not in out, out
  '' + trial.denials + lib.optionalString (selinux != null) ''

    with subtest("an agent outside its sandbox, held by SELinux alone"):
        machine.succeed(alice(
            f"mkdir ~/escaped && cd ~/escaped && echo {victim} >victim.pid"
            " && setfattr -n security.selinux -v system_u:object_r:agent_data_t . victim.pid"
        ))
        machine.succeed(alice(
            # The host's own directories below an empty root: the policy keeps agents from searching
            # the real one, where the probe could not even load its libraries.
            "cd ~/escaped && bwrap --tmpfs / --dev-bind /nix/store /nix/store --dev-bind /home /home"
            " --dev-bind /run /run --dev-bind /etc /etc --dev-bind /dev /dev --dev-bind /proc /proc"
            " --dev-bind /bin /bin --dev-bind /usr /usr --dir /tmp --exec-label system_u:system_r:agent_t ${probe}"
        ))
        held = verdicts(machine.succeed("cat /home/alice/escaped/probe.txt"))
        for attack in attacks:
            print("SELINUX-ALONE", attack, held.get(attack))
        # The policy leaves network sockets, abstract ones included, to the network namespace.
        network = {"abstract-socket", "loopback", "host-lan-address", "host-public-address", "lan"}
        if "${toString selinux}" == "enforcing":
            escaped = {a for a in attacks if held.get(a) != "blocked"}
            assert escaped <= network, escaped
  '' + trial.denials + lib.optionalString (selinux != null) ''
    # Log-only mode is of no use if what it logs does not arrive.
    machine.succeed("grep -qE 'scontext=[^ ]*:agent_t' /tmp/avc")
  '';
}
