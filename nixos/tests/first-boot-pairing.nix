# A new computer is paired during first-boot setup, and stays paired: its identity goes from the
# setup session through minos-setupd into the encrypted home, the device key into uxp-keyd, and
# uxp-agent goes on as the same device. Then both computers use each other through /uxp.
#
# The setup window itself is left out: the test sends what it sends.
{ pkgs, self }:
let
  inherit (pkgs) lib;
  packages = self.packages.${pkgs.stdenv.hostPlatform.system};
  setupHome = "/run/minos-setup/home";

  # Firmware that says Secure Boot is on, for the key service only (see key-service.nix).
  fakeEfivars = pkgs.runCommand "fake-efivars" { } ''
    mkdir $out
    guid=8be4df61-93ca-11d2-aa0d-00e098032b8c
    printf '\6\0\0\0\1' > $out/SecureBoot-$guid
    printf '\6\0\0\0\0' > $out/SetupMode-$guid
  '';

  common = {
    imports = [ self.nixosModules.default ];
    minos.uxp.enable = true;
    minos.uxp.fabric = {
      enable = true;
      agentPackage = packages.uxp-agent;
      fsdPackage = packages.uxp-fsd;
      guestGatewayPackage = null;
    };
    environment.systemPackages = [ pkgs.jq pkgs.socat packages.uxp-mcp-bridge ];
    virtualisation.cores = 2;
    virtualisation.memorySize = 2048;
  };
in
pkgs.testers.nixosTest {
  name = "first-boot-pairing";
  skipTypeCheck = true;

  # A computer that is in use and lets the other one in.
  nodes.desk = {
    imports = [ common ];
    minos.uxp.mountOwner = "alice";
    users.users.alice = {
      isNormalUser = true;
      uid = 1000;
      linger = true;
    };
  };

  # A new one, with what nixos/modules/bare-metal.nix sets up for the first boot.
  nodes.tablet = {
    imports = [ common ];
    minos.uxp.mountOwner = "root";
    minos.approvalScreen.enable = true;
    minos.keyService.enable = true;
    systemd.services.uxp-keyd.serviceConfig.BindReadOnlyPaths = [
      "${fakeEfivars}:/sys/firmware/efi/efivars"
    ];
    hardware.graphics.enable = true;
    fonts.packages = [ pkgs.dejavu_fonts ];
    services.homed.enable = true;
    services.homed.settings.Home = {
      DefaultStorage = "luks";
      DefaultFileSystemType = "ext4";
    };
    security.loginDefs.settings = {
      UID_MAX = lib.mkForce 60513;
      GID_MAX = lib.mkForce 60513;
    };
    environment.systemPackages = [ pkgs.openssl ];
    users.groups.minos-setup = { };
    users.users.minos-setup = {
      isSystemUser = true;
      group = "minos-setup";
      home = setupHome;
    };
    systemd.tmpfiles.rules = [
      "d /mnt/state 0755 root root -"
      "d /run/minos-setup 0750 root minos-setup -"
      "d ${setupHome} 0700 minos-setup minos-setup -"
    ];
    virtualisation = {
      useEFIBoot = true;
      tpm.enable = true;
      diskSize = 8192;
      qemu.options = [ "-vga none -device virtio-gpu-pci" ];
    };
  };

  testScript = ''
    import json
    import shlex

    SETUP = "${setupHome}"
    SEED = "/mnt/state/persist/current/var/lib/minos/firstboot-uxp-seed/ada"


    def agent(machine, user, *command, socket=None):
        """Runs uxp-agent as `user` and returns the result."""
        uid = machine.succeed(f"id -u {user}").strip()
        socket = socket or f"/run/user/{uid}/uxp-agent.sock"
        line = shlex.join(["uxp-agent", "--socket", socket, *command])
        return json.loads(machine.succeed(f"runuser -u {user} -- {line}"))["result"]


    def user_unit(machine, user, action):
        uid = machine.succeed(f"id -u {user}").strip()
        machine.succeed(f"runuser -u {user} -- env XDG_RUNTIME_DIR=/run/user/{uid} systemctl --user {action}")


    def wait_online(machine, user, peer):
        def online(_last):
            peers = agent(machine, user, "status")["peers"]
            return any(p["alias"] == peer and p["online"] for p in peers)

        retry(online, timeout_seconds=90)


    def log_in():
        tablet.succeed("chvt 1")
        tablet.wait_until_tty_matches("1", "login: ")
        tablet.send_chars("ada\n")
        tablet.wait_until_tty_matches("1", "Password: ")
        tablet.send_chars("secret123\n")
        tablet.wait_until_succeeds("mountpoint -q /home/ada", timeout=90)
        uid = tablet.succeed("id -u ada").strip()
        tablet.wait_for_file(f"/run/user/{uid}/uxp-agent.sock", timeout=90)
        return uid


    start_all()
    desk.wait_for_unit("multi-user.target")
    tablet.wait_for_unit("multi-user.target")
    desk.wait_for_file("/run/user/1000/uxp-agent.sock")
    desk_ip = desk.succeed("ip -4 -json addr show eth1 | jq -r '.[0].addr_info[0].local'").strip()

    with subtest("the setup session joins the other computer"):
        tablet.succeed(
            f"install -d -m 0700 -o minos-setup -g minos-setup {SETUP}/uxp {SETUP}/share {SETUP}/.config {SETUP}/.config/minos",
            "systemd-run --unit=setup-agent --uid=minos-setup --gid=minos-setup "
            f"uxp-agent run --name tablet --config-dir {SETUP}/uxp --share-dir {SETUP}/share "
            f"--socket {SETUP}/uxp/uxp-agent.sock --listen 0.0.0.0:7443",
        )
        setup_socket = f"{SETUP}/uxp/uxp-agent.sock"
        tablet.wait_for_file(setup_socket)
        uri = agent(desk, "alice", "invite", "--advertise", f"{desk_ip}:7443")["uri"]
        tablet.succeed(
            "systemd-run --unit=setup-join --uid=minos-setup -p RemainAfterExit=yes "
            + shlex.join(["uxp-agent", "--socket", setup_socket, "join", uri, "--consent", "exec"])
        )
        desk.wait_until_succeeds(
            "runuser -u alice -- uxp-agent --socket /run/user/1000/uxp-agent.sock status | jq -e '.result.pending_enrols[0].id'",
            timeout=60,
        )
        request = agent(desk, "alice", "status")["pending_enrols"][0]
        agent(desk, "alice", "approve", request["id"])

        def joined(_last):
            return len(agent(tablet, "minos-setup", "status", socket=setup_socket)["peers"]) == 1

        retry(joined, timeout_seconds=60)
        before = agent(tablet, "minos-setup", "status", socket=setup_socket)
        size = int(tablet.succeed(f"stat -c %s {SETUP}/uxp/agent-state.json"))
        print("STATE SIZE", size)

    with subtest("the account is made, and the identity is kept for it"):
        identity = {"version": 3, "device_name": "tablet", "device_id": before["device_id"], "agent_managed": True,
                    "fabric": {"mode": "standalone", "fabric_id": before["fabric_id"]}, "created_at": 1}
        tablet.succeed(
            f"runuser -u minos-setup -- tee {SETUP}/.config/minos/uxp-identity.json <<< " + shlex.quote(json.dumps(identity)),
            "systemd-run --unit=setupd -p Group=minos-setup -E PATH=/run/current-system/sw/bin "
            "${packages.uxp-boot}/bin/uxp-boot firstboot-setupd --socket /run/minos-setup/setup.sock --state /mnt/state",
        )
        tablet.wait_for_file("/run/minos-setup/setup.sock")
        account = json.dumps({"username": "ada", "real_name": "Ada", "password": "secret123"})
        answer = tablet.succeed(
            f"echo {shlex.quote(account)} | runuser -u minos-setup -- socat -t120 - UNIX-CONNECT:/run/minos-setup/setup.sock"
        )
        assert json.loads(answer)["ok"], answer
        tablet.succeed("systemctl stop setup-agent", f"test -s {SEED}/agent-state.json")
        tablet.fail(f"test -e {SETUP}/uxp/agent-state.json")
        tablet.succeed("systemctl restart minos-uxp-mountpoint.service")

    with subtest("after the first login it is the same device, still paired"):
        uid = log_in()
        try:
            wait_online(tablet, "ada", "desk")
        finally:
            print(tablet.execute(f"journalctl -b --no-pager -u uxp-agent@{uid} -u uxp-keyd | tail -40")[1])
            print(tablet.execute("journalctl -b --no-pager _SYSTEMD_USER_UNIT=minos-firstboot-seed-import.service "
                                 "+ _SYSTEMD_USER_UNIT=minos-firstboot-state-adopt.service + _SYSTEMD_USER_UNIT=uxp-key-login.service")[1])
        wait_online(desk, "alice", "tablet")
        after = agent(tablet, "ada", "status")
        for field in ["device_id", "fabric_id"]:
            assert after[field] == before[field], (field, before[field], after[field])
        assert after["pair_again"] == [] and not after["needs_update"], after
        tablet.succeed("test -s /home/ada/.config/minos/uxp-identity.json")
        assert tablet.succeed(f"ls -A {SEED} 2>/dev/null || true").strip() == ""

    with subtest("no private key is left outside the key service"):
        state = f"/var/lib/uxp-agent/{uid}/agent-state.json"
        assert "private_keys" not in json.loads(tablet.succeed(f"cat {state}"))
        tablet.fail("grep -rl private_keys /home/ada/.config /mnt/state/persist /run/minos-setup")

    with subtest("both use each other through the mount"):
        # COSMIC would start it with the graphical session.
        user_unit(desk, "alice", "start uxp-fsd.service")
        user_unit(tablet, "ada", "start uxp-fsd.service")
        for machine, user, peer in [(desk, "alice", "tablet"), (tablet, "ada", "desk")]:
            machine.wait_until_succeeds(f"runuser -u {user} -- ls /uxp/dev/{peer}/sys", timeout=60)
            print(machine.succeed(f"runuser -u {user} -- find /uxp/dev/{peer} -maxdepth 3"))
            info = json.loads(machine.succeed(f"runuser -u {user} -- cat /uxp/dev/{peer}/sys/info.json"))
            assert info["alias"] == peer, info
            # The value itself is a CBOR map.
            first = machine.succeed(f"runuser -u {user} -- head -c1 /uxp/dev/{peer}/sys/battery | od -An -tx1").strip()
            assert first[0] in "ab", first
            json.loads(machine.succeed(f"runuser -u {user} -- cat /uxp/dev/{peer}/sys/battery.json"))
            status = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "fabric.device.status", "arguments": {"_minos": {"peer": peer}}}}
            answer = machine.succeed(f"echo {shlex.quote(json.dumps(status))} | runuser -u {user} -- "
                                     "env UXP_ROOT=/uxp MINOS_DEV_LEASE=1 uxp-mcp-bridge")
            assert "x86_64" in answer or "aarch64" in answer, answer

        desk.succeed("runuser -u alice -- sh -c 'mkdir -p ~/UXP-Shared && head -c 3000000 /dev/urandom > ~/UXP-Shared/blob'")
        blob = desk.succeed("sha256sum < /home/alice/UXP-Shared/blob")
        assert tablet.succeed("runuser -u ada -- cat /uxp/dev/desk/fs/blob | sha256sum") == blob

    with subtest("a command written to the mount runs, once the owner allows it"):
        spawn = json.dumps({"argv": ["/bin/sh", "-c", "echo from-$(uname -n)"]})
        write = f"runuser -u alice -- sh -c {shlex.quote(f'echo {shlex.quote(spawn)} > /uxp/dev/tablet/ipc/exec')}"
        print("CONSENTS", agent(tablet, "ada", "status")["consents"], agent(desk, "alice", "status")["consents"])
        desk.succeed(write)
        task = desk.wait_until_succeeds("runuser -u alice -- ls /uxp/dev/tablet/ipc/proc | grep .", timeout=30).split()[0]
        desk.wait_until_succeeds(f"runuser -u alice -- grep -q from-tablet /uxp/dev/tablet/ipc/proc/{task}/stdio", timeout=30)
        json.loads(desk.succeed(f"runuser -u alice -- cat /uxp/dev/tablet/ipc/proc/{task}/status.json"))

    with subtest("an earlier generation gets back the state it can read"):
        folder = f"/var/lib/uxp-agent/{uid}"
        tablet.succeed(
            f"systemctl stop uxp-agent@{uid}",
            # What a later version does: a copy, then its own format.
            f"cp -p {folder}/agent-state.json {folder}/agent-state.v4.json",
            f"jq '.version = 5 | .peers = {{}}' {folder}/agent-state.v4.json > {folder}/agent-state.json",
            f"systemctl start uxp-agent@{uid}",
        )
        wait_online(tablet, "ada", "desk")
        assert json.loads(tablet.succeed(f"cat {folder}/agent-state.v5.json"))["version"] == 5

    with subtest("it is still paired after a restart"):
        tablet.shutdown()
        tablet.start()
        tablet.wait_for_unit("multi-user.target")
        log_in()
        wait_online(tablet, "ada", "desk")
        assert agent(tablet, "ada", "status")["device_id"] == before["device_id"]
  '';
}
