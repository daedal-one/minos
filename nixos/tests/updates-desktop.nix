# A new version of MinOS in the desktop: one notification, which opens System > Updates in Settings,
# and the buttons there. The updater itself is replaced; minos-update tests that one.
{ pkgs, self }:
let
  greetdLoginPy = import ./greetd-login.nix { inherit pkgs; };
  report =
    status:
    pkgs.writeShellScript "report" ''
      echo '${builtins.toJSON status}' > /run/minos/new
      mv /run/minos/new /run/minos/update-status.json
    '';
in
pkgs.testers.nixosTest {
  name = "updates-desktop";
  skipTypeCheck = true;
  enableOCR = true;
  extraPythonPackages = p: [ p.pillow ];

  nodes.machine =
    { lib, ... }:
    {
      imports = [ self.nixosModules.default ];
      minos.cosmic.enable = true;
      # Our build of cosmic-settings.
      minos.cosmic.hudBridge = true;
      minos.updates.enable = true;
      # So that both steps are left to the user.
      minos.updates.autoStage = false;
      boot.kernelParams = [ "minos.gen=1" ];
      systemd.tmpfiles.rules = [ "f /mnt/state/cache/uxp/db/watermark.json 0644 root root - {}" ];
      systemd.timers.minos-updater.enable = false;
      systemd.services.minos-updater.serviceConfig.ExecStart = lib.mkForce (report {
        available_generation = 2;
        last_checked_unix = 1;
      });
      systemd.services.minos-update-install.serviceConfig.ExecStart = lib.mkForce (report {
        staged_generation = 2;
        last_checked_unix = 1;
      });
      users.users.alice = {
        isNormalUser = true;
        password = "secret123";
        extraGroups = [ "wheel" "video" ];
      };
      environment.systemPackages = [ pkgs.python3 ];
      virtualisation.memorySize = 4096;
      virtualisation.cores = 4;
      virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
    };

  testScript = ''
    import csv
    import json
    import os
    import shlex
    import subprocess
    import tempfile
    from PIL import Image

    ${builtins.readFile ./screen.py}

    machine.wait_for_unit("greetd.service")
    greeter_sock = machine.wait_until_succeeds(
        "tr '\\0' '\\n' < /proc/$(pgrep -u cosmic-greeter -f 'cosmic-greeter$' | head -n1)/environ | sed -n 's/^GREETD_SOCK=//p'",
        timeout=60,
    ).strip()
    start_cosmic = machine.succeed("readlink -f /run/current-system/sw/bin/start-cosmic").strip()
    env = ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=COSMIC", "XDG_SESSION_DESKTOP=COSMIC"]
    cmd = ["/run/current-system/sw/bin/env", *env, start_cosmic]
    machine.succeed(
        f"python3 ${greetdLoginPy} {shlex.quote(greeter_sock)} alice secret123 "
        f"{shlex.quote(json.dumps(cmd))} {shlex.quote(json.dumps(env))}"
    )
    machine.wait_until_succeeds("pgrep -u alice -f cosmic-panel", timeout=90)
    machine.sleep(10)

    def user(cmd):
        return f"systemctl --user -M alice@ {cmd}"

    def toggle_notifications():
        # The bell in the panel. A new notification is on the screen for a few seconds only.
        click_at(1226, 16)
        machine.sleep(1)

    machine.succeed(
        "echo '{\"secure_boot_posture\": \"enrolled_custom\", \"tpm2_sealed\": true, \"has_recovery_key\": true}'"
        " > /run/minos/hardware-trust.json"
    )
    machine.wait_until_succeeds(user("is-active minos-update-notice.service"), timeout=30)

    with subtest("Settings shows the version and the protection"):
        machine.succeed(
            "systemd-run --user -M alice@ --collect --unit=settings"
            " --setenv=PATH=/run/wrappers/bin:/run/current-system/sw/bin /run/current-system/sw/bin/cosmic-settings updates"
        )
        wait_for("Not checked yet")
        for text in ["Secure Boot", "Automatic, by the security chip", "Only on this computer"]:
            wait_for(text)
        machine.screenshot("settings-not-checked")

    with subtest("a check finds a version, and it is announced"):
        click("Check now")
        wait_for("Version 2 is available")
        machine.sleep(5)
        toggle_notifications()
        wait_for("MinOS version 2 is available")
        machine.screenshot("available")
        toggle_notifications()

    with subtest("the user downloads it"):
        click("Download")
        wait_for("Version 2 is ready.")
        machine.screenshot("ready")

    with subtest("a click on the notification opens the page"):
        machine.succeed(user("stop settings"))
        machine.wait_until_fails("pgrep -u alice -f 'cosmic-settings updates'")
        machine.sleep(5)
        toggle_notifications()
        machine.screenshot("list")
        click("MinOS version 2 is ready")
        wait_for("Version 2 is ready.")
        machine.screenshot("opened")

    with subtest("it is not announced again"):
        machine.succeed("systemctl start minos-update-install.service")
        machine.sleep(3)
        toggle_notifications()
        machine.screenshot("not-again")
        assert not find("MinOS version 2 is ready")
        toggle_notifications()

    with subtest("Restart asks first"):
        click("Restart")
        wait_for("Cancel")
        machine.screenshot("restart")
  '';
}
