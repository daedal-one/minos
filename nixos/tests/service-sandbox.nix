# The sandboxes of the units MinOS defines: they still do their job, stay under an exposure limit,
# and uxp-agent (with the commands it runs) cannot reach what it has no business with.
#
# COSMIC is left out to keep the image small; none of these units is part of it. Without the UXP
# source (as in CI) a stub stands in for uxp-agent, under the same unit.
{ pkgs, self }:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;

  # Binds the control socket and the QUIC port and answers the two requests vault escrow makes.
  stubAgent = pkgs.writeScriptBin "uxp-agent" ''
    #!${pkgs.python3}/bin/python3
    import json, os, socket, sys

    args = sys.argv[1:]
    path = args[args.index("--socket") + 1]
    if "--listen" in args:
        udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        udp.bind(("0.0.0.0", int(args[args.index("--listen") + 1].rsplit(":", 1)[1])))
    if os.path.exists(path):
        os.unlink(path)
    server = socket.socket(socket.AF_UNIX)
    server.bind(path)
    os.chmod(path, 0o600)
    server.listen()
    status = {"fabric_id": "test-fabric", "device_id": "test-device", "peers": [{"device_id": "peer"}]}
    while True:
        conn, _ = server.accept()
        with conn, conn.makefile("rwb") as stream:
            for line in stream:
                reply = status if json.loads(line)["cmd"] == "status" else {}
                stream.write(json.dumps({"ok": True, "result": reply}).encode() + b"\n")
                stream.flush()
  '';

  haveUxp = builtins.pathExists (self.inputs.uxp + "/uxp-fabric-node");
  agent = if haveUxp then self.packages.${system}.uxp-agent else stubAgent;

  flatpakRepo =
    pkgs.runCommand "minos-test-flatpak-repo"
      {
        nativeBuildInputs = [
          pkgs.flatpak
          pkgs.gnupg
          pkgs.ostree
        ];
      }
      ''
        export GNUPGHOME=$TMPDIR/gnupg
        mkdir -m 0700 $GNUPGHOME
        gpg --batch --passphrase "" --quick-gen-key test@example.invalid ed25519 sign never
        mkdir -p $out/repo
        ostree --repo=$out/repo init --mode=archive-z2
        flatpak build-update-repo --gpg-sign=test@example.invalid --gpg-homedir=$GNUPGHOME $out/repo
        printf '[Flatpak Repo]\nTitle=Test\nUrl=file://%s\nGPGKey=%s\n' \
          "$out/repo" "$(gpg --export test@example.invalid | base64 -w0)" > $out/flathub.flatpakrepo
      '';

  # Units that only exist on bare metal are scored from their generated files.
  bareMetal =
    let
      selfStub = self // {
        packages = self.packages // {
          ${system} = self.packages.${system} // {
            minos-launcher = pkgs.writeShellScriptBin "minos-launcher" "sleep infinity";
            uxp-agent = null;
          };
        };
        nixosModules = self.nixosModules // {
          default = import ../modules {
            self = selfStub;
            craftInputs = { };
          };
        };
      };
    in
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit system;
      modules = [
        (import ../profiles/bare-metal.nix { self = selfStub; })
        {
          minos.cosmic.enable = false;
          minos.craftApps.enable = false;
          minos.agentShell.enable = false;
          minos.uxp.fabric.enable = false;
        }
      ];
    }).config;

  # Highest exposure accepted, in tenths, as `systemd-analyze security --offline` scores the unit.
  # For user units that score counts "runs as root", which they do not.
  bareMetalLimits = {
    minos-boot-check = 76;
    minos-boot-guard = 90;
    minos-bless-boot = 25;
    minos-tpm2-firstboot-seal = 56;
    minos-greeter-state = 16;
    minos-flatpak-state = 13;
    minos-setupd = 16;
    minos-updater = 35;
    minos-update-install = 35;
  };
  systemLimits = {
    "uxp-agent@" = 22;
    uxp-clip-token = 14;
    uxp-pairing-peers = 12;
    minos-uxp-mountpoint = 17;
    minos-firefox-policies = 12;
    minos-flathub = 22;
    minos-hardware-trust-sync = 12;
    minos-vault-escrow = 15;
  };
  userLimits = {
    uxp-agent = 38;
    uxp-agent-bus = 82;
    uxp-clipd = 24;
    minos-hud-tokens = 15;
    minos-firstboot-seed-import = 16;
  };

  # Runs in a unit with uxp-agent's serviceConfig, like a command a paired device runs.
  probe = pkgs.writeShellScript "minos-test-agent-probe" ''
    export PATH=${
      lib.makeBinPath [
        pkgs.coreutils
        pkgs.systemd
        pkgs.util-linux
        pkgs.libnotify
        pkgs.python3
        pkgs.bubblewrap
      ]
    }:/run/wrappers/bin
    set -e # a misspelt check must fail the unit, not be skipped
    failed=0
    must() { if "$@"; then echo "ok: $*"; else echo "FAIL (refused): $*"; failed=1; fi; }
    mustnot() { if "$@"; then echo "FAIL (allowed): $*"; failed=1; else echo "ok, refused: $*"; fi; }
    write() { echo probe >> "$1"; }
    cd "$HOME"

    mustnot cat .ssh/id_test
    mustnot write .ssh/authorized_keys
    mustnot ls .gnupg/private
    mustnot cat .config/mozilla/firefox/logins.json
    mustnot cat .config/minos/agent.json
    mustnot write .config/autostart/probe.desktop
    mustnot write .config/systemd/probe.service
    mustnot write .bashrc
    mustnot write .bash_profile
    mustnot write .bash_login
    mustnot write .profile
    mustnot write .pam_environment
    mustnot write .local/share/applications/probe.desktop
    mustnot write .local/state/nix/probe
    mustnot write .config/mise/config.toml
    mustnot write .local/share/mise/shims/probe
    mustnot write .local/state/mise/trusted-configs/probe
    mustnot write .cache/mise/probe
    mustnot write .config/containers/containers.conf
    mustnot write .local/share/containers/probe
    mustnot ls .var/app
    mustnot ls .local/share/flatpak
    mustnot ls "$XDG_RUNTIME_DIR/minos-mcp"
    mustnot ls "$XDG_RUNTIME_DIR/minos-hud"
    mustnot ls "$XDG_RUNTIME_DIR/minos-apps"
    mustnot ls "$XDG_RUNTIME_DIR/doc"
    mustnot ls "$XDG_RUNTIME_DIR/podman"
    mustnot mv .config .config.moved
    mustnot mv .local .local.moved
    mustnot mv .local/share .local/share.moved
    mustnot mv .config/autostart .config/autostart.moved
    mustnot rm -rf .ssh
    mustnot write /etc/probe
    mustnot write /var/probe
    mustnot ls /var/lib/uxp-agent
    mustnot ls /var/lib/uxp-agent/1000

    # Ways out to an unsandboxed process.
    mustnot systemd-run --user --wait true
    mustnot env DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus" busctl --user status
    mustnot busctl --user call org.freedesktop.systemd1 /org/freedesktop/systemd1 \
      org.freedesktop.systemd1.Manager Reload
    mustnot ls "/proc/$(cat "$XDG_RUNTIME_DIR/outside.pid")/root/"
    mustnot sudo -n true

    must write .config/uxp/probe
    mkdir -p UXP-Shared Documents
    must write UXP-Shared/probe
    must write Documents/probe
    must write .config/other-program
    must write "$XDG_RUNTIME_DIR/probe"
    must write /tmp/probe
    must cat /run/minos/uxp-pairing-peers
    must busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications \
      org.freedesktop.Notifications GetServerInformation
    mustnot mv .local/share/minos-apps .local/share/minos-apps.moved
    mustnot touch .local/share/minos-apps/org.mozilla.firefox/probe
    must mkdir -p .local/share/minos-apps/ai.storyteller.probe
    must bwrap --unshare-all --ro-bind / / --proc /proc --dev /dev true
    must python3 -c 'import socket; socket.socket(socket.AF_INET, socket.SOCK_DGRAM).bind(("0.0.0.0", 0))'
    must python3 -c 'import socket; s = socket.socket(socket.AF_UNIX); s.connect("'"$XDG_RUNTIME_DIR"'/uxp-agent.sock")'
    exit $failed
  '';
in
pkgs.testers.nixosTest {
  name = "service-sandbox";

  nodes.machine =
    { config, ... }:
    {
      imports = [ self.nixosModules.default ];

      minos.uxp.enable = true;
      minos.uxp.mountOwner = "root";
      minos.uxp.clipboard.enable = true;
      minos.uxp.fabric.enable = true;
      minos.uxp.fabric.agentPackage = agent;
      # Built from the UXP source as well, and not under test.
      minos.uxp.fabric.guestGatewayPackage = null;
      minos.appStore.enable = true;
      minos.appStore.flathub.url = "file://${flatpakRepo}/flathub.flatpakrepo";
      minos.browser.enable = true;
      minos.updates.enable = true;
      # Flatpak wants a portal; COSMIC would bring its own.
      xdg.portal.extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
      xdg.portal.config.common.default = "*";

      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        linger = true;
      };

      virtualisation = {
        memorySize = 3072;
        cores = 4;
        qemu.options = [
          "-fw_cfg name=opt/minos/uxp-clip-token,string=${lib.concatStrings (lib.genList (_: "ab") 32)}"
          "-fw_cfg name=opt/minos/uxp-pairing-peers,string=10.0.2.2:7443"
        ];
      };

      environment.systemPackages = [
        pkgs.jq
        pkgs.openssl
        pkgs.efitools
        pkgs.sbsigntool
      ];

      systemd.user.services.minos-test-notifications = {
        wantedBy = [ "default.target" ];
        serviceConfig.ExecStart = "${pkgs.dbus}/bin/dbus-test-tool echo --session --name=org.freedesktop.Notifications";
      };

      systemd.user.services.minos-test-agent-probe = {
        serviceConfig =
          removeAttrs config.systemd.user.services.uxp-agent.serviceConfig [
            "ExecStart"
            "Restart"
            "RestartSec"
          ]
          // {
            Type = "oneshot";
            ExecStart = "${probe}";
          };
      };
    };

  testScript = ''
    import re

    USER_UNITS = ${builtins.toJSON userLimits}
    SYSTEM_UNITS = ${builtins.toJSON systemLimits}
    BARE_METAL_UNITS = ${
      builtins.toJSON (
        lib.mapAttrs (name: limit: {
          inherit limit;
          path = "${bareMetal.systemd.units."${name}.service".unit}/${name}.service";
        }) bareMetalLimits
      )
    }


    def user(command):
        return machine.succeed(f"su alice -c 'XDG_RUNTIME_DIR=/run/user/1000 {command}'")


    def show_logs(unit, flag="-u"):
        print(machine.execute(f"journalctl -b --no-pager {flag} {unit} | tail -40")[1])


    machine.wait_for_unit("multi-user.target")
    machine.wait_for_unit("user@1000.service")

    with subtest("system units do their work"):
        for unit in ["uxp-clip-token", "uxp-pairing-peers", "minos-uxp-mountpoint", "minos-firefox-policies"]:
            machine.wait_for_unit(f"{unit}.service")
        machine.succeed("test \"$(stat -c '%U %G %a' /run/minos/uxp-clip-token)\" = 'root users 440'")
        machine.succeed("grep -qx 10.0.2.2:7443 /run/minos/uxp-pairing-peers")

        machine.succeed("mkdir -p /etc/minos/firefox-policies.d")
        machine.succeed("""echo '{"policies":{"DisableAppUpdate":true}}' > /etc/minos/firefox-policies.d/a.json""")
        machine.succeed("systemctl restart minos-firefox-policies.service")
        machine.succeed("jq -e '.policies.DisableAppUpdate and .policies.DisableTelemetry' /etc/firefox/policies/policies.json")

        machine.succeed("mkdir -p /mnt/state/persist/current/var/lib/minos")
        machine.succeed("echo alice > /mnt/state/persist/current/var/lib/minos/setup-complete")
        machine.succeed("systemctl restart minos-uxp-mountpoint.service")
        machine.succeed("test \"$(stat -c %U /uxp)\" = alice")

        try:
            machine.wait_until_succeeds("flatpak remotes --system --columns=name | grep -qx flathub", timeout=120)
        finally:
            show_logs("minos-flathub")

    with subtest("user units do their work"):
        for unit in ["minos-hud-tokens", "uxp-agent-bus", "uxp-agent"]:
            try:
                machine.wait_for_unit(f"{unit}.service", "alice", timeout=120)
            finally:
                show_logs(unit, "--user-unit")
        user("systemctl --user show-environment | grep -qx PHOTOCRAFT_CONTROL_PORT=41701")
        user("test -s /run/user/1000/minos-hud/pdfcraft.token")
        machine.wait_for_file("/run/user/1000/uxp-agent.sock")
        machine.wait_until_succeeds("ss -uln | grep -q :7443")
        user("""echo "{\\"cmd\\":\\"status\\"}" | ${pkgs.socat}/bin/socat -t5 - UNIX-CONNECT:/run/user/1000/uxp-agent.sock | grep -q device_id""")

        user("systemctl --user start uxp-clipd.service")
        machine.sleep(5)
        user("systemctl --user is-active uxp-clipd.service")
        assert user("systemctl --user show -P NRestarts uxp-clipd.service").strip() == "0"

        seed = "/mnt/state/persist/current/var/lib/minos/firstboot-uxp-seed"
        machine.succeed(f"mkdir -p {seed}/alice && chmod 0711 {seed} && echo '{{}}' > {seed}/alice/agent.json && chown -R alice {seed}/alice")
        machine.succeed("su alice -c 'XDG_RUNTIME_DIR=/run/user/1000 systemctl --user restart minos-firstboot-seed-import.service'")
        user("test -f ~/.config/minos/agent.json")
        machine.fail(f"test -e {seed}/alice/agent.json")

    with subtest("uxp-agent and the commands it runs stay inside the sandbox"):
        user("mkdir -p ~/.ssh ~/.gnupg/private ~/.config/mozilla/firefox")
        user("echo secret | tee ~/.ssh/id_test ~/.config/mozilla/firefox/logins.json >/dev/null")
        user("cat ~/.ssh/id_test ~/.config/mozilla/firefox/logins.json ~/.config/minos/agent.json >/dev/null")
        # An unsandboxed process of the same user, whose root directory is a way around the sandbox.
        machine.succeed("systemd-run --uid=alice --unit=minos-test-outside sleep 600")
        machine.succeed("systemctl show -P MainPID minos-test-outside > /run/user/1000/outside.pid")
        user("ls /proc/$(cat /run/user/1000/outside.pid)/root/ >/dev/null")
        try:
            user("systemctl --user start minos-test-agent-probe.service")
        finally:
            show_logs("minos-test-agent-probe", "--user-unit")
        user("test ! -e ~/.config/autostart/probe.desktop && test ! -e ~/.ssh/authorized_keys")

    with subtest("vault escrow and trust status"):
        machine.succeed("uxp-boot init-device-sb --state /mnt/state --esp /tmp/esp")
        machine.succeed("rm -f /run/minos/hardware-trust.json && systemctl restart minos-hardware-trust-sync.service")
        machine.succeed("jq -e 'has(\"tpm2_sealed\")' /run/minos/hardware-trust.json")
        # Stands in for a paired agent, on the user's 0600 socket, whichever agent is under test.
        user("systemctl --user stop uxp-agent.service")
        machine.succeed(
            "systemd-run --uid=alice --unit=minos-test-escrow-peer "
            "${stubAgent}/bin/uxp-agent run --socket /run/user/1000/uxp-agent.sock"
        )
        machine.wait_for_file("/run/user/1000/uxp-agent.sock")
        try:
            machine.succeed("systemctl start minos-vault-escrow.service")
        finally:
            show_logs("minos-vault-escrow")
        machine.succeed("jq -e '.escrowed_to_fabric == \"test-fabric\"' /mnt/state/persist/current/var/lib/uxp/hardware-vault.json")

    with subtest("nothing failed to start, and early units form no ordering cycle"):
        machine.fail("journalctl -b | grep -E 'ordering cycle|status=226/NAMESPACE|status=218/CAPABILITIES|status=228/SECCOMP'")
        print(machine.succeed("systemctl --failed --no-legend"))

    with subtest("exposure stays under the limit of each unit"):
        units = [(name, f"/etc/systemd/system/{name}.service", limit) for name, limit in SYSTEM_UNITS.items()]
        units += [(name, f"/etc/systemd/user/{name}.service", limit) for name, limit in USER_UNITS.items()]
        for name, unit in BARE_METAL_UNITS.items():
            units.append((name, str(unit["path"]), int(unit["limit"])))
        over = []
        for name, path, limit in units:
            status, out = machine.execute(f"systemd-analyze security --offline=true --threshold={limit} {path} 2>&1")
            score = re.search(r"Overall exposure level for \S+: ([0-9.]+)", out)
            assert score, out
            print(f"EXPOSURE {name} {score.group(1)} limit {limit / 10}")
            if status != 0:
                over.append(name)
        assert not over, f"over their exposure limit: {over}"
  '';
}
