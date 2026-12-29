# Repositories on an HTTPS server: a system update that replaces the publisher's key, and
# extensions from MinOS and from someone else, on a real installation (installed-machine.nix).
{ pkgs, self }:
let
  inherit (pkgs) lib;
  system = pkgs.stdenv.hostPlatform.system;
  machine = import ./installed-machine.nix { inherit pkgs self; };
  inherit (machine) uxpBoot;

  # Test keys only: a seed in the store is no secret.
  keys = pkgs.runCommand "minos-test-keys" { nativeBuildInputs = [ uxpBoot ]; } ''
    for name in old new friend; do uxp-boot keygen --out "$out/$name"; done
  '';
  # The image holds key files by content, so they are read back while evaluating.
  keyFile = name: pkgs.writeText "${name}.pub" (builtins.readFile "${keys}/${name}/publisher.pub");

  certificate = pkgs.runCommand "minos-test-certificate" { nativeBuildInputs = [ pkgs.openssl ]; } ''
    mkdir "$out"
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 36500 \
      -subj /CN=server -addext subjectAltName=DNS:server -keyout "$out/key.pem" -out "$out/cert.pem"
  '';

  # Generation 1 knows both keys and is signed with the old one; generation 2 has only the new.
  release =
    generation: trusted:
    machine.release generation [
      {
        minos.repositories.minos = {
          sources = [ "fabric:" "https://server/minos" ];
          keyFiles = map keyFile trusted;
        };
        security.pki.certificateFiles = [ "${certificate}/cert.pem" ];
        networking.hosts."192.168.1.2" = [ "server" ];
      }
    ];
  releases = {
    "1" = release 1 [ "old" "new" ];
    "2" = release 2 [ "new" ];
  };

  extension =
    name:
    import ../lib/extension-builder.nix {
      inherit pkgs lib name;
      summary = "The ${name} command";
      packages = [ (pkgs.writeShellScriptBin name "echo ${name} works") ];
    };

  repoImage =
    pkgs.runCommand "minos-repositories-test-repo"
      {
        nativeBuildInputs = [
          uxpBoot
          pkgs.squashfsTools
        ];
      }
      ''
        mkdir -p "$TMPDIR/image/os" "$TMPDIR/image/www/friend" "$out"
        cd "$TMPDIR/image"
        system() {
          uxp-boot publish --repo "$1" --store-root /nix/store --paths-file "$3/store-paths" \
            --uki "$4" --rescue-uki "$5" --gen "$2" --channel stable --arch ${system} --seed "${keys}/$6/publisher.seed"
        }
        extension() {
          uxp-boot ext publish --repo "$1" --name "$2" --revision 1 --seed "${keys}/$4/publisher.seed" \
            --paths-file "$3/store-paths" --exports "$3/exports.json" --metadata "$3/metadata.json"
        }
        system os 1 ${releases."1".closure} ${releases."1".uki} ${releases."1".rescueUki} old
        cp ${releases."1".systemdBootEfi} os/ukis/systemd-boot${releases."1".efiArch}.efi
        cp -al os www/minos
        system www/minos 2 ${releases."2".closure} ${releases."2".uki} ${releases."2".rescueUki} new

        extension www/minos ours ${extension "ours"} new
        extension www/minos both ${extension "both"} new
        extension www/friend theirs ${extension "theirs"} friend
        extension www/friend both ${extension "both"} friend
        # Signed with a key that counts elsewhere.
        extension www/friend wrong ${extension "wrong"} new
        uxp-boot repo create --repo www/friend --name friend --seed ${keys}/friend/publisher.seed
        mksquashfs . "$out/repo.img" -all-root -comp zstd -processors "$NIX_BUILD_CORES" -no-progress
      '';
in
pkgs.testers.nixosTest {
  name = "minos-repositories";

  nodes.installer = machine.installer {
    ovmf = machine.firmware;
    minosInstall = machine.minosInstall releases."1";
  };
  nodes.server = {
    networking.firewall.allowedTCPPorts = [ 443 ];
    networking.primaryIPAddress = lib.mkForce "192.168.1.2";
    boot.kernelModules = [ "loop" ];
    services.nginx = {
      enable = true;
      virtualHosts.server = {
        onlySSL = true;
        sslCertificate = "${certificate}/cert.pem";
        sslCertificateKey = "${certificate}/key.pem";
        root = "/srv/repo/www";
      };
    };
    systemd.tmpfiles.rules = [ "d /srv/repo" ];
  };
  # Its disk never offers the repository: everything after the installation comes from the server.
  nodes.target = machine.installed {
    ovmf = machine.firmware;
    inherit repoImage;
  };

  testScript = ''
    import os

    def boot(generation, first=False):
        target.start(allow_reboot=first)
        target.wait_for_unit("multi-user.target")
        target.execute("systemctl is-system-running --wait")
        target.succeed(f"grep -qw minos.gen={generation} /proc/cmdline")
        target.succeed("ip link set eth1 up; ip addr replace 192.168.1.3/24 dev eth1")
        target.wait_until_succeeds("curl -fsS https://server/friend/repository.json", timeout=60)

    installer.wait_for_unit("multi-user.target")
    installer.succeed("mkdir -p /run/repo && mount -o loop,ro ${repoImage}/repo.img /run/repo")
    installer.succeed("minos-install --yes --disk /dev/vdb --repo /run/repo/os 2>&1")
    installer.shutdown()
    # Before the next line, which would give the server the installed disk too.
    server.wait_for_unit("nginx.service")
    server.succeed("mount -o loop,ro ${repoImage}/repo.img /srv/repo")
    os.environ["NIX_DISK_IMAGE"] = str(installer.state_dir / "empty0.qcow2")

    boot(1, first=True)

    with subtest("the list of the image is shown"):
        out = target.succeed("minos repo list")
        assert "minos (part of MinOS)" in out and "your own devices" in out and "https://server/minos" in out, out

    with subtest("an extension comes from the server by name"):
        assert "from minos" in target.succeed("minos ext enable ours")

    with subtest("someone else's repository counts only for its own extensions"):
        target.fail("minos ext enable theirs")
        target.fail("minos repo add https://server/friend < /dev/null")
        assert "Key: " in target.succeed("minos repo add https://server/friend --yes")
        out = target.succeed("minos ext list")
        assert "theirs rev=1" in out and "wrong cannot be used" in out, out
        assert "from friend" in target.succeed("minos ext enable theirs")
        target.fail("minos ext enable wrong")
        code, out = target.execute("minos ext enable both 2>&1")
        assert code != 0 and "minos/both or friend/both" in out, out
        target.fail("minos repo add https://server/minos --yes")

    with subtest("an update over HTTPS brings the new key"):
        target.succeed("minos update >&2", timeout=600)
        assert "generation 2 is ready" in target.succeed("minos status")
        target.shutdown()
        boot(2)
        out = target.succeed("minos status")
        assert "generation 2" in out and "ours" in out and "theirs" in out, out
        for name in ["ours", "theirs"]:
            assert f"{name} works" in target.succeed(f"/run/minos-ext/bin/{name}")
        out = target.succeed("minos repo list")
        assert out.split("friend")[0].count("Key: ") == 1, out
        # What the old key signed is not accepted any more.
        target.fail(
            "uxp-boot verify-release --release /mnt/state/cache/uxp/releases/gen-1.json --pubkey ${keyFile "new"}"
        )

    with subtest("without the repository its extensions are not loaded"):
        target.succeed("minos repo remove friend")
        target.shutdown()
        boot(2)
        target.succeed("test -e /run/minos-ext/bin/ours && test ! -e /run/minos-ext/bin/theirs")
  '';
}
