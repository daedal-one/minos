# A whole COSMIC login (greeter, compositor, panel, daemons, apps) with nixpkgs' COSMIC packages.
# Run without SELinux for a baseline, then with it: failures that appear only there are its doing.
{ pkgs, selinux ? "permissive" }:
let
  inherit (pkgs) lib;
  trial = import ./selinux-trial.nix { inherit lib pkgs; mode = selinux; };
in
pkgs.testers.nixosTest {
  name = "cosmic-session" + trial.suffix;

  nodes.machine = {
    imports = [ trial.module trial.store ];
    services.desktopManager.cosmic.enable = true;
    services.displayManager.cosmic-greeter.enable = true;
    services.displayManager.autoLogin = {
      enable = true;
      user = "alice";
    };
    # As in the MinOS image (minos.cosmic.pureRust); nothing here is under test.
    services.orca.enable = lib.mkForce false;
    services.speechd.enable = lib.mkForce false;
    services.gvfs.enable = lib.mkForce false;
    services.geoclue2.enable = lib.mkForce false;
    services.system76-scheduler.enable = lib.mkForce false;
    services.gnome.gnome-keyring.enable = lib.mkForce false;
    users.users.alice = {
      isNormalUser = true;
      uid = 1000;
      extraGroups = [ "wheel" "video" ];
      password = "test";
    };
    virtualisation.memorySize = 4096;
    virtualisation.cores = 4;
    virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
  };

  testScript = ''
    import shlex

    RUNTIME = "/run/user/1000"


    def user(command):
        environment = (
            f"export XDG_RUNTIME_DIR={RUNTIME} DBUS_SESSION_BUS_ADDRESS=unix:path={RUNTIME}/bus "
            "WAYLAND_DISPLAY=wayland-1 XDG_CURRENT_DESKTOP=COSMIC XDG_SESSION_TYPE=wayland; "
        )
        return "su alice -c " + shlex.quote(environment + command)


    machine.wait_for_unit("graphical.target")
    machine.wait_for_file(f"{RUNTIME}/wayland-1", timeout=180)
    ${trial.begin}
    with subtest("the desktop comes up"):
        for name in ["cosmic-comp", "cosmic-session", "cosmic-panel", "cosmic-bg", "cosmic-settings-daemon", "cosmic-notifications", "cosmic-app-library"]:
            machine.wait_until_succeeds(f"pgrep -u alice -f '[/ ]?{name}'", timeout=120)
            print("RUNNING", name)
        machine.wait_until_succeeds(user("busctl --user call org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop org.freedesktop.DBus.Peer Ping"), timeout=60)

    with subtest("apps start and stay up"):
        apps = ["cosmic-files", "cosmic-term", "cosmic-edit", "cosmic-settings"]
        for name in apps:
            machine.succeed(user(f"systemd-run --user --unit=try-{name} -p RemainAfterExit=yes --setenv=WAYLAND_DISPLAY --setenv=XDG_CURRENT_DESKTOP {name}"))
        machine.sleep(20)
        for name in apps:
            # Some of them fork and leave their first process.
            machine.succeed(f"pgrep -u alice -f '(^|/)[.]?{name}'")
        machine.screenshot("desktop")

    with subtest("lock and unlock, and a second login on a text console"):
        machine.succeed("loginctl lock-sessions")
        machine.sleep(3)
        machine.succeed("loginctl unlock-sessions")
        machine.send_key("ctrl-alt-f4")
        machine.wait_until_tty_matches("4", "login: ")
        machine.send_chars("alice\n")
        machine.wait_until_tty_matches("4", "Password: ")
        machine.send_chars("test\n")
        machine.send_chars("sudo -S -p x id -u <<<test > /tmp/sudo-id\n")
        machine.wait_until_succeeds("grep -qx 0 /tmp/sudo-id", timeout=30)

    print("FAILED-SYSTEM", machine.execute("systemctl --failed --no-legend --plain")[1])
    print("FAILED-USER", machine.execute(user("systemctl --user --failed --no-legend --plain"))[1])
    print("CRASHES", machine.execute("coredumpctl list --no-legend --no-pager 2>/dev/null")[1])
    print("BOOT", machine.execute("systemd-analyze")[1])
    print("CLOSURE", machine.execute("nix path-info -S /run/current-system 2>/dev/null")[1])
  '' + trial.denials;
}
