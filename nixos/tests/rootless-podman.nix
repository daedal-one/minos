# Rootless Podman for an encrypted systemd-homed account, which NixOS does not know about: the
# subordinate IDs come from nixos/modules/containers.nix. The tools are those that the
# dev-containers extension exports.
{ pkgs, self }:
let
  inherit (pkgs) lib;
  extension = (import ../lib/dev-extensions.nix { inherit pkgs; }).dev-containers;
  # What the initrd hands to the activation step for a mounted extension.
  active = pkgs.runCommand "active-extensions.json" { nativeBuildInputs = [ pkgs.jq ]; } ''
    jq -Rn --slurpfile exports ${extension}/exports.json --slurpfile info ${extension}/metadata.json \
      '[inputs | ltrimstr("/nix/store/")] as $paths | { generation: 1, extensions: [{ signature: "", statement: {
        name: "dev-containers", revision: 1, arch: "${pkgs.stdenv.hostPlatform.system}", info: $info[0],
        installed_size: 0, erofs_cid: ("0" * 64), abi: { kind: "userspace", os_abi: "26.05" },
        store_paths: $paths, exports: $exports[0], timestamp: 0 } }] }' < ${extension}/store-paths > $out
  '';
  uxpBoot = self.packages.${pkgs.stdenv.hostPlatform.system}.uxp-boot;
  image = pkgs.dockerTools.buildImage {
    name = "minos-test";
    tag = "latest";
    copyToRoot = pkgs.busybox;
    config.Cmd = [ "/bin/sh" ];
  };
in
pkgs.testers.nixosTest {
  name = "rootless-podman";
  skipTypeCheck = true;

  nodes.machine = {
    imports = [ self.nixosModules.default ];
    minos.containers.enable = true;
    services.homed.enable = true;
    security.loginDefs.settings = {
      UID_MAX = lib.mkForce 60513;
      GID_MAX = lib.mkForce 60513;
    };
    minos.baseTools.enable = true; # man
    # The commands of the extension come last, as on a real machine.
    environment.extraInit = ''export PATH="$PATH:/run/minos-ext/bin"'';
    environment.systemPackages = [ pkgs.openssl ];
    virtualisation.memorySize = 2048;
    virtualisation.diskSize = 6144;
    virtualisation.additionalPaths = [ extension image ];
  };

  testScript = ''
    import json
    import shlex

    machine.wait_for_unit("multi-user.target")
    machine.wait_for_unit("systemd-homed.service")
    machine.succeed("${uxpBoot}/bin/uxp-boot ext activate --active-file ${active}")

    pw_hash = machine.succeed("printf 'secret123\n' | openssl passwd -6 -stdin").strip()
    identity = {
        "userName": "ada",
        "disposition": "regular",
        "storage": "luks",
        "fileSystemType": "ext4",
        "diskSize": 1024 * 1024 * 1024,
        "privileged": {"hashedPassword": [pw_hash]},
        "secret": {"password": ["secret123"]},
    }
    machine.succeed("homectl create --identity=- <<'EOF'\n" + json.dumps(identity) + "\nEOF")
    uid = int(machine.succeed("id -u ada"))

    # A real login on a console: it unlocks the home and starts the user's systemd.
    machine.wait_until_tty_matches("1", "login: ")
    machine.send_chars("ada\n")
    machine.wait_until_tty_matches("1", "Password: ")
    machine.send_chars("secret123\n")
    machine.wait_until_succeeds(f"systemctl is-active user@{uid}.service", timeout=120)
    machine.succeed("mountpoint /home/ada")

    def ada(command):
        return machine.succeed(
            f"systemd-run --machine=ada@.host --user --quiet --collect --pipe --wait "
            f"/run/current-system/sw/bin/bash -lc {shlex.quote(command)}"
        )

    with subtest("The account has its own subordinate IDs"):
        start = 524288 + (uid - 60001) * 65536
        for f in ("/etc/subuid", "/etc/subgid"):
            assert machine.succeed(f"grep -c '^{uid}:{start}:65536$' {f}").strip() == "1"
        id_map = [line.split() for line in ada("podman unshare cat /proc/self/uid_map").splitlines()]
        assert id_map == [["0", str(uid), "1"], ["1", str(start), "65536"]], id_map

    with subtest("man finds the pages of the extension"):
        page = machine.succeed("readlink -f /run/minos-ext/share/man/man1/podman-run.1.gz").strip()
        assert ada("man -w podman-run").strip() == page
        assert "podman run" in ada("man podman-run | cat")
        machine.succeed("grep -x containers /etc/minos-features")

    with subtest("Podman runs a container without root"):
        ada("podman load -i ${image}")
        assert ada("podman info --format '{{.Host.Security.Rootless}} {{.Store.GraphDriverName}}'").strip() == "true overlay"
        assert ada("podman run --rm localhost/minos-test id -u").strip() == "0"
        assert ada("podman run --rm --user 1000:1000 localhost/minos-test id -u").strip() == "1000"

    with subtest("Files of other container users are kept in the encrypted home"):
        ada("podman volume create data")
        ada("podman run --rm -v data:/data localhost/minos-test sh -c 'echo hi > /data/f && chown 1000:1000 /data/f'")
        assert ada("podman run --rm -v data:/data localhost/minos-test stat -c %u /data/f").strip() == "1000"
        path = ada("podman volume inspect data --format '{{.Mountpoint}}'").strip()
        assert path.startswith("/home/ada/"), path
        assert machine.succeed(f"stat -c %u {path}/f").strip() == str(start + 999)

    with subtest("A published port answers"):
        # Typed on the console: a container left running belongs to the user's session.
        machine.send_chars("podman run -d -p 8080:80 localhost/minos-test sh -c 'echo hello > /index.html; httpd -f -p 80 -h /'\n")
        machine.wait_until_succeeds("curl -fs http://127.0.0.1:8080/ | grep -x hello", timeout=30)

    with subtest("Building an image works"):
        ada("mkdir -p ~/b && printf 'FROM localhost/minos-test\nRUN echo built > /made\n' > ~/b/Containerfile")
        ada("podman build -t made ~/b")
        assert ada("podman run --rm localhost/made cat /made").strip() == "built"
  '';
}
