# The app sandbox with the real wrapper, portals and cosmic-comp. Every isolation check is run a
# second time without the sandbox, where it has to come out the other way.
{ pkgs, self, selinux ? "permissive" }:
let
  inherit (pkgs) lib;
  trial = import ../selinux-trial.nix { inherit lib pkgs; mode = selinux; };
  sandbox = import ../../lib/sandbox-app { inherit pkgs; };

  # `probe COMMAND...` runs a command inside a sandbox.
  probeProgram = pkgs.runCommand "probe-1" { } ''
    mkdir -p $out/bin $out/share/applications
    printf '#!${pkgs.runtimeShell}\nexec "$@"\n' > $out/bin/probe
    chmod +x $out/bin/probe
    cp $out/bin/probe $out/bin/probe-cli
    printf '[Desktop Entry]\nType=Application\nName=Probe\nExec=%s %%F\n' $out/bin/probe \
      > $out/share/applications/eu.minos.probe.desktop
  '';
  probe = sandbox {
    package = probeProgram;
    appId = "eu.minos.Probe";
    gui = [ "probe" ];
    cli = [ "probe-cli" ];
  };

  python = pkgs.python3.withPackages (p: [ p.pygobject3 ]);
  typelibs = "${pkgs.glib.out}/lib/girepository-1.0";
  choose = pkgs.writeShellScriptBin "choose" ''
    GI_TYPELIB_PATH=${typelibs} exec ${python}/bin/python3 ${./choose.py} "$@"
  '';
  chooserPortal = pkgs.writeTextDir "share/xdg-desktop-portal/portals/minostest.portal" ''
    [portal]
    DBusName=org.freedesktop.impl.portal.desktop.minostest
    Interfaces=org.freedesktop.impl.portal.FileChooser
  '';

  # Makes Firefox report its sandbox and active policies, unwrapped and sandboxed alike.
  firefoxReport = ''
    Services.obs.addObserver(async () => {
      // Read before anything is awaited: the snapshot can disturb what follows.
      const policies = JSON.stringify(Services.policies.getActivePolicies());
      const downloads = Services.dirsvc.get("Home", Components.interfaces.nsIFile);
      downloads.append("Downloads");
      downloads.append("report.json");
      const { Troubleshoot } = ChromeUtils.importESModule("resource://gre/modules/Troubleshoot.sys.mjs");
      const { sandbox } = await Troubleshoot.snapshot();
      delete sandbox.syscallLog;
      // IOUtils belongs to windows, not to the autoconfig scope.
      const { IOUtils } = Services.wm.getMostRecentWindow("navigator:browser");
      await IOUtils.writeUTF8(downloads.path, JSON.stringify({ sandbox, policies: JSON.parse(policies) }));
    }, "browser-delayed-startup-finished");
  '';

  # A Flatpak runtime and app built in the VM: a static shell, and a manifest asking for everything.
  flatpakSources = pkgs.runCommand "flatpak-probe-sources" { } ''
    mkdir -p $out/runtime/files/bin $out/runtime/usr $out/app/files/bin
    cp ${pkgs.busybox-sandbox-shell}/bin/busybox $out/runtime/files/bin/sh
    printf '[Runtime]\nname=eu.minos.Platform\n' > $out/runtime/metadata
    printf '#!/bin/sh\nexec /bin/sh "$@"\n' > $out/app/files/bin/probe
    chmod +x $out/app/files/bin/probe
    cat > $out/app/metadata <<EOF2
    [Application]
    name=eu.minos.FlatpakProbe
    runtime=eu.minos.Platform/x86_64/1
    command=probe

    [Context]
    shared=network;ipc;
    sockets=x11;wayland;session-bus;system-bus;ssh-auth;
    devices=all;
    filesystems=host;home;~/.ssh;
    features=devel;

    [Session Bus Policy]
    org.freedesktop.Flatpak=talk
    org.freedesktop.systemd1=talk
    EOF2
  '';
in
pkgs.testers.nixosTest {
  name = "app-sandbox" + trial.suffix;

  nodes.machine =
    { config, pkgs, ... }:
    {
      imports = [
        self.nixosModules.default
        trial.module
        trial.store
      ];

      minos.browser.enable = true;
      programs.firefox.autoConfig = firefoxReport;
      minos.craftApps.enable = true;
      minos.appStore.enable = true;
      minos.appStore.flathub.enable = false;

      virtualisation.memorySize = 6144;
      virtualisation.cores = 4;
      virtualisation.diskSize = 4096;
      virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
      # As on bare metal, where this is a bind mount from the state partition.
      virtualisation.fileSystems."/var/lib/flatpak" = {
        device = "/var/lib/flatpak-state";
        fsType = "none";
        options = [
          "bind"
          "x-systemd.requires=flatpak-state.service"
        ];
      };
      systemd.services.flatpak-state = {
        unitConfig.DefaultDependencies = false;
        serviceConfig.Type = "oneshot";
        script = "mkdir -p /var/lib/flatpak-state";
      };

      hardware.graphics.enable = true;
      security.polkit.enable = true;
      services.speechd.enable = false;
      services.pipewire = {
        enable = true;
        pulse.enable = true;
      };
      fonts.packages = [ pkgs.dejavu_fonts ];
      xdg.portal = {
        extraPortals = [
          pkgs.xdg-desktop-portal-cosmic
          chooserPortal
        ];
        config.common = {
          default = [ "cosmic" ];
          "org.freedesktop.impl.portal.FileChooser" = [ "minostest" ];
        };
      };
      services.greetd = {
        enable = true;
        settings.default_session = {
          user = "alice";
          command = toString (
            pkgs.writeShellScript "test-session" ''
              export XDG_CURRENT_DESKTOP=COSMIC XDG_SESSION_TYPE=wayland
              exec ${pkgs.cosmic-comp}/bin/cosmic-comp ${pkgs.writeShellScript "session-ready" ''
                ${pkgs.systemd}/bin/systemctl --user import-environment WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE
                ${pkgs.systemd}/bin/systemctl --user start test-session.target
                echo "$WAYLAND_DISPLAY" > /tmp/wayland-display
                exec ${pkgs.coreutils}/bin/sleep infinity
              ''} > /tmp/compositor.log 2>&1
            ''
          );
        };
      };
      # graphical-session.target, which the portals need, cannot be started by hand.
      systemd.user.targets.test-session.bindsTo = [ "graphical-session.target" ];
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
        extraGroups = [ "video" ];
      };
      environment.systemPackages = [
        probe
        choose
        pkgs.jq
        pkgs.socat
        pkgs.wayland-utils
        pkgs.xdg-user-dirs
      ];
      # For the test's own scripts, not part of MinOS.
      system.extraDependencies = [
        python
        flatpakSources
      ];
    };

  testScript =
    { nodes, ... }:
    let
      machine = nodes.machine;
      firefox = machine.programs.firefox.finalPackage.unsandboxed;
      craft = machine.minos.craftApps.packages;
    in
    ''
      import json
      import shlex

      FIREFOX = "${firefox}/bin/firefox"
      VECTORCRAFT = "${craft.vectorcraft}/bin/vectorcraft"
      HOME = "/home/alice"
      RUNTIME = "/run/user/1000"


      def user(command):
          display = machine.succeed("cat /tmp/wayland-display").strip()
          environment = (
              f"export XDG_RUNTIME_DIR={RUNTIME} DBUS_SESSION_BUS_ADDRESS=unix:path={RUNTIME}/bus "
              f"WAYLAND_DISPLAY={display} XDG_CURRENT_DESKTOP=COSMIC XDG_SESSION_TYPE=wayland; cd; "
          )
          return "su alice -c " + shlex.quote(environment + command)


      def sandboxed(script):
          return user("probe sh -c " + shlex.quote(script))


      def background(unit, command):
          machine.succeed(user(
              f"systemd-run --user --collect --unit={unit} "
              "--setenv=WAYLAND_DISPLAY --setenv=XDG_CURRENT_DESKTOP "
              "--setenv=VECTORCRAFT_CONTROL_PORT=41702 " + command
          ))


      def stop(unit):
          machine.succeed(user(f"systemctl --user stop {unit}"))


      def pid_of(comm):
          return machine.wait_until_succeeds(f"pgrep -o -u alice -f '^[^ ]*/{comm}'", timeout=90).strip()


      machine.wait_for_unit("multi-user.target")
      machine.wait_for_file("/tmp/wayland-display", timeout=120)
      ${trial.begin}
      machine.succeed(user(
          "mkdir -p .ssh Documents Downloads && echo KEY > .ssh/id_ed25519 && echo DOC > Documents/note.txt "
          "&& echo OTHER > Documents/other.txt && echo DOWN > Downloads/d.txt"
      ))
      background("dummy-agent", f"${pkgs.socat}/bin/socat UNIX-LISTEN:{RUNTIME}/uxp-agent.sock,fork EXEC:/run/current-system/sw/bin/echo")
      background("host-marker", "${pkgs.coreutils}/bin/sleep 4242")
      background("host-port", "${pkgs.socat}/bin/socat TCP-LISTEN:5555,bind=127.0.0.1,fork EXEC:/run/current-system/sw/bin/echo")
      machine.wait_for_file(f"{RUNTIME}/uxp-agent.sock")
      machine.wait_for_open_port(5555)

      with subtest("isolation, and the same checks without the sandbox"):
          checks = {
              "read ~/.ssh": f"cat {HOME}/.ssh/id_ed25519",
              "read another file": f"cat {HOME}/Documents/note.txt",
              "uxp-agent.sock": f"echo | socat - UNIX-CONNECT:{RUNTIME}/uxp-agent.sock",
              "host processes": "grep -l 4242 /proc/[0-9]*/cmdline 2>/dev/null | xargs -r grep -a -q '^[^ ]*sleep'",
              "unfiltered session bus (systemd1)": "busctl --user call org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.DBus.Peer Ping",
              "system bus": "busctl --system call org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.DBus.Peer Ping",
              "host loopback": "echo | socat - TCP:127.0.0.1:5555",
          }
          for name, script in checks.items():
              machine.fail(sandboxed(script))
              machine.succeed(user("sh -c " + shlex.quote(script)))
              print(f"ok: {name}")
          machine.succeed(sandboxed(f"echo mine > {HOME}/own && grep -q mine {HOME}/own"))
          machine.succeed(f"grep -q mine {HOME}/.local/share/minos-apps/eu.minos.Probe/own")
          machine.fail(f"test -e {HOME}/own")
          machine.fail(sandboxed("touch /nix/store/x"))
          machine.succeed(sandboxed("grep -q '^NoNewPrivs:.1' /proc/self/status"))
          environment = machine.succeed(user("SECRET_TOKEN=x probe env"))
          assert "SECRET_TOKEN" not in environment, environment

      with subtest("portal Desktop is reachable, the runtime directory holds only what was given"):
          machine.succeed(sandboxed("busctl --user call org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop org.freedesktop.DBus.Peer Ping"))
          print(machine.succeed(sandboxed(f"find {RUNTIME} -maxdepth 1 | sort")))

      with subtest("Wayland security context"):
          privileged = ["zwlr_layer_shell_v1", "zwp_virtual_keyboard_manager_v1", "ext_image_copy_capture_manager_v1", "ext_data_control_manager_v1", "wp_security_context_manager_v1"]
          inside = machine.succeed(sandboxed("wayland-info"))
          outside = machine.succeed(user("wayland-info"))
          assert "xdg_wm_base" in inside, inside
          for interface in privileged:
              assert interface in outside, f"{interface} not offered to unsandboxed clients"
              assert interface not in inside, f"{interface} offered inside the sandbox"

      with subtest("file chooser and document portal"):
          background("chooser", "--setenv=GI_TYPELIB_PATH=${typelibs} ${python}/bin/python3 ${./chooser.py}")
          machine.succeed(user("echo /home/alice/Documents/note.txt > /tmp/chooser-pick"))
          machine.wait_until_succeeds(user("busctl --user status org.freedesktop.impl.portal.desktop.minostest"))
          opened = machine.succeed(sandboxed('p=$(choose OpenFile) && echo "$p" && cat "$p" && echo CHANGED >> "$p"'))
          assert f"{RUNTIME}/doc/" in opened and "DOC" in opened, opened
          machine.succeed(f"grep -q CHANGED {HOME}/Documents/note.txt")
          machine.succeed(user("echo /home/alice/Documents/saved.txt > /tmp/chooser-pick"))
          saved = machine.succeed(sandboxed('p=$(choose SaveFile) && echo "$p" && echo SAVED > "$p.tmp" 2>/dev/null; echo SAVED > "$p"'))
          assert f"{RUNTIME}/doc/" in saved, saved
          machine.succeed(f"grep -q SAVED {HOME}/Documents/saved.txt")
          machine.fail(sandboxed(f"grep -r OTHER {RUNTIME}/doc"))

      with subtest("files named on the command line"):
          assert "DOC" in machine.succeed(user("probe cat Documents/note.txt"))
          assert "DOC" in machine.succeed(user(f"probe sh -c 'cat \"$0\"' file://{HOME}/Documents/note.txt"))
          machine.succeed(user("probe sh -c 'echo ARG >> \"$0\"' Documents/note.txt"))
          machine.succeed(f"grep -q ARG {HOME}/Documents/note.txt")
          machine.fail(user("probe cat .ssh/id_ed25519"))
          machine.succeed(user("cat .ssh/id_ed25519"))

      with subtest("command-line programs see only the files they name"):
          machine.succeed(user("probe-cli cp Documents/note.txt Documents/copy.txt && grep -q ARG Documents/copy.txt"))
          machine.fail(user("probe-cli cat Documents/other.txt Documents/note.txt.missing /dev/null | grep -q KEY"))
          machine.fail(user("probe-cli sh -c 'cat Documents/other.txt' Documents/note.txt"))
          # A file the app was not asked to write is not copied back.
          machine.succeed(user("probe-cli sh -c 'echo planted > .bashrc.planted; echo x > \"$0\"' out.txt && test -f out.txt"))
          machine.fail(f"test -e {HOME}/.bashrc.planted")
          # Nor is a link followed.
          machine.succeed(user("probe-cli sh -c 'ln -s /home/alice/.ssh/id_ed25519 \"$0\"' link.txt"))
          machine.fail(f"test -e {HOME}/link.txt -o -L {HOME}/link.txt")

      with subtest("Firefox: policies and its own content sandbox"):
          background("web", "${python}/bin/python3 -m http.server 8080 --bind 127.0.0.1 --directory /tmp")
          machine.wait_for_open_port(8080)

          def firefox_report(unit, command):
              machine.succeed(f"rm -f {HOME}/Downloads/report.json")
              background(unit, command + " http://127.0.0.1:8080/first")
              machine.wait_until_succeeds(f"jq -e .sandbox {HOME}/Downloads/report.json", timeout=180)
              report = json.loads(machine.succeed(f"cat {HOME}/Downloads/report.json"))
              main = pid_of("firefox")
              children = machine.wait_until_succeeds(
                  "for p in $(pgrep -u alice); do case \"$(cat /proc/$p/comm)\" in 'Isolated Web Co') echo $p;; esac; done | grep .",
                  timeout=90,
              ).split()

              def process(pid):
                  status = machine.succeed(f"grep -E '^(Seccomp|NoNewPrivs):' /proc/{pid}/status").split()
                  own = [n for n in ["user", "net", "ipc", "pid"]
                         if machine.succeed(f"readlink /proc/{pid}/ns/{n}") != machine.succeed(f"readlink /proc/{main}/ns/{n}")]
                  return (tuple(status), tuple(own))

              return report, sorted({process(p) for p in children}), main

          machine.succeed(user("mkdir /tmp/ff-plain"))
          unwrapped, unwrapped_processes, pid = firefox_report("firefox-unwrapped", f"{FIREFOX} -no-remote -profile /tmp/ff-plain")
          machine.succeed(f"test -e /proc/{pid}/root{HOME}/.ssh/id_ed25519")
          stop("firefox-unwrapped")
          machine.wait_until_fails("pgrep -u alice -f '^[^ ]*/firefox'")

          wrapped, wrapped_processes, pid = firefox_report("firefox", "/run/current-system/sw/bin/firefox")
          print("unwrapped", json.dumps(unwrapped["sandbox"]), unwrapped_processes)
          print("sandboxed", json.dumps(wrapped["sandbox"]), wrapped_processes)
          assert wrapped["sandbox"] == unwrapped["sandbox"], "Firefox's own sandbox changed"
          assert wrapped_processes == unwrapped_processes, "content processes are confined differently"
          assert wrapped["sandbox"]["effectiveContentSandboxLevel"] >= 4
          for name in ["DisableTelemetry", "DisableFirefoxStudies", "DisableAppUpdate"]:
              assert wrapped["policies"].get(name) is True, wrapped["policies"]
          machine.succeed(f"grep -q '^name=org.mozilla.firefox$' /proc/{pid}/root/.flatpak-info")
          machine.fail(f"test -e /proc/{pid}/root{HOME}/.ssh")
          machine.fail(f"test -e /proc/{pid}/root{RUNTIME}/uxp-agent.sock")
          machine.succeed(f"test -e /proc/{pid}/root{HOME}/Downloads/d.txt")
          machine.screenshot("firefox")

          # Opening a link while it runs reaches the same instance, from a second sandbox.
          background("firefox-second", "/run/current-system/sw/bin/firefox http://127.0.0.1:8080/second")
          machine.wait_until_succeeds(user("journalctl --user -u web | grep -q 'GET /second'"), timeout=90)
          machine.wait_until_fails(user("systemctl --user is-active firefox-second"), timeout=60)
          machine.succeed(f"kill -0 {pid}")
          stop("firefox")

      with subtest("ArtCraft: starts, opens a named file, no network or control port"):
          background("pdfcraft", "/run/current-system/sw/bin/pdfcraft Documents/note.txt")
          pid = pid_of("pdfcraft")
          machine.sleep(20)
          machine.succeed(f"kill -0 {pid}")
          machine.succeed(f"grep -q '^name=ai.storyteller.pdfcraft$' /proc/{pid}/root/.flatpak-info")
          machine.fail(f"test -e /proc/{pid}/root{HOME}/.ssh")
          machine.succeed(f"test $(grep -c : /proc/{pid}/net/dev) = 1")
          machine.succeed(user("flatpak documents --columns=path,application | grep note.txt | grep ai.storyteller.pdfcraft"))
          machine.screenshot("pdfcraft")
          print(machine.succeed(user("journalctl --user -u pdfcraft --no-pager | tail -20")))
          stop("pdfcraft")

          # VectorCraft's control server has no authentication: unsandboxed it answers anyone.
          ping = "echo '{\"id\":1,\"method\":\"auth\",\"params\":{\"token\":\"x\"}}' | socat -t5 - TCP:127.0.0.1:41702"
          background("vectorcraft-unwrapped", f"{VECTORCRAFT}")
          machine.wait_for_open_port(41702, timeout=90)
          print("unsandboxed vectorcraft answers auth with:", machine.succeed(ping))
          stop("vectorcraft-unwrapped")
          machine.wait_for_closed_port(41702)
          background("vectorcraft", "/run/current-system/sw/bin/vectorcraft")
          pid = pid_of("vectorcraft")
          machine.sleep(20)
          machine.succeed(f"kill -0 {pid}")
          machine.fail(ping + " | grep .")
          machine.screenshot("vectorcraft")
          stop("vectorcraft")
          print(machine.succeed(user("vectorcraft-cli commands | head -c 200")))

      with subtest("Flatpak: the global override, and relaxing one app"):
          machine.succeed("test -L /var/lib/flatpak/overrides/global && findmnt /var/lib/flatpak")
          # As its autostart entry does in a COSMIC session: xdg-download means what it says there.
          machine.succeed(user("xdg-user-dirs-update"))
          machine.succeed(
              "cp -r --no-preserve=mode ${flatpakSources} /tmp/fp && chmod +x /tmp/fp/runtime/files/bin/sh /tmp/fp/app/files/bin/probe"
              " && mkdir -p /tmp/fp/app/export"
              " && ${pkgs.flatpak}/bin/flatpak build-export --runtime --files=files /tmp/fp/repo /tmp/fp/runtime 1"
              " && ${pkgs.flatpak}/bin/flatpak build-export /tmp/fp/repo /tmp/fp/app 1"
              " && flatpak remote-add --system --no-gpg-verify probe /tmp/fp/repo"
              " && flatpak install --system -y probe eu.minos.Platform//1 eu.minos.FlatpakProbe//1"
          )

          def app(script):
              return user("flatpak run eu.minos.FlatpakProbe -c " + shlex.quote(script))

          def context():
              return machine.succeed(app('while read -r line; do echo "$line"; done < /.flatpak-info'))

          info = context()
          print(info)
          machine.fail(app(f"read -r k < {HOME}/.ssh/id_ed25519"))
          machine.fail(app(f"read -r k < {HOME}/Documents/note.txt"))
          machine.fail(app(f"test -e {RUNTIME}/uxp-agent.sock"))
          machine.succeed(app(f"read -r k < {HOME}/Downloads/d.txt"))
          machine.succeed(app("test -e /dev/dri"))
          assert "org.freedesktop.Flatpak=talk" not in info and "org.freedesktop.systemd1=talk" not in info, info
          for gone in ["x11", "session-bus", "system-bus", "ssh-auth"]:
              assert gone not in info.split("sockets=")[1].split("\n")[0], info

          # Without the override the same app reads the key.
          machine.succeed("rm /var/lib/flatpak/overrides/global")
          machine.succeed(app(f"read -r k < {HOME}/.ssh/id_ed25519"))
          # It is put back at boot.
          machine.succeed("systemd-tmpfiles --create --remove --boot && test -L /var/lib/flatpak/overrides/global")
          machine.fail(app(f"read -r k < {HOME}/.ssh/id_ed25519"))

          machine.succeed(user("flatpak override --user --filesystem=home eu.minos.FlatpakProbe"))
          machine.succeed(app(f"read -r k < {HOME}/Documents/note.txt"))
          print(machine.succeed(user("flatpak info --show-permissions eu.minos.FlatpakProbe")))
          machine.succeed(user("flatpak override --user --reset eu.minos.FlatpakProbe"))
          machine.fail(app(f"read -r k < {HOME}/Documents/note.txt"))
    ''
    + trial.denials;
}
