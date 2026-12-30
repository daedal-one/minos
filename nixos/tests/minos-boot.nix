# `heavy = false` leaves out the browser, app store, AgentShell and Craft apps.
{ pkgs, self, heavy ? true }:
pkgs.testers.nixosTest {
  name = "minos-boot";

  nodes.machine =
    { ... }:
    {
      imports = [ self.nixosModules.default ];

      minos.cosmic.enable = true;
      minos.uxp.enable = true;
      # Prebuilt nixpkgs Craft apps, so the test compiles none of them.
      minos.craftApps.enable = heavy;
      minos.craftApps.apps = [ "photocraft" "vectorcraft" "wordcraft" "pdfcraft" ];
      minos.agentShell.enable = heavy;
      minos.appStore.enable = heavy;
      minos.browser.enable = heavy;

      # As in the desktop VM profile; the modules do not install it.
      environment.systemPackages = [
        self.packages.${pkgs.stdenv.hostPlatform.system}.uxp-mcp-bridge
      ];
      users.users.alice = {
        isNormalUser = true;
        extraGroups = [ "wheel" "video" "audio" ];
      };
    };

  testScript = { nodes, ... }: let
    sessions = "${nodes.machine.services.displayManager.sessionData.desktops}/share/wayland-sessions";
    apps = "/run/current-system/sw/share/applications";
  in ''
    machine.wait_for_unit("multi-user.target")

    # Verify all three MinOS binaries are installed and executable
    machine.succeed("command -v uxp-mcp-bridge")
    machine.succeed("command -v minos-launcher")
    machine.succeed("command -v cosmic-applet-uxp")

    # Everyday command-line tools and man pages (minos.baseTools)
    for tool in "file jq rsync tree unzip vim zip git htop lsof killall strace dig lspci lsusb".split():
        machine.succeed(f"command -v {tool}")
    machine.succeed("man -w rsync git git-commit")

    # mise reads the MinOS defaults, and ordinary Linux programs find a loader (minos.devTools)
    machine.succeed("su -l alice -c 'mise settings get all_compile' | grep -qx false")
    machine.succeed("su -l alice -c 'mise settings get paranoid' | grep -q config")
    machine.succeed("su -l alice -c 'echo $PATH' | grep -q ':/home/alice/.local/share/mise/shims'")
    machine.succeed("test -e /lib/ld-linux-aarch64.so.1 || test -e /lib64/ld-linux-x86-64.so.2")

    # Verify COSMIC panel applet desktop entry is registered for zero-patch discovery
    machine.succeed("test -f /run/current-system/sw/share/applications/com.minos.CosmicAppletUxp.desktop")

    # Smoke-test uxp-mcp-bridge MCP JSON-RPC initialize + tools/list + fabric monitoring over /tmp/uxp
    machine.succeed("""
      mkdir -p /tmp/uxp/dev/builder/ipc/proc /tmp/uxp/dev/watch/sys
      echo '{"level":88}' > /tmp/uxp/dev/watch/sys/battery.json
      echo '{"id":"nix-build-1"}' > /tmp/uxp/dev/builder/ipc/proc/nix-build-1.json

      printf '%s\n%s\n' \
        '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
      | UXP_ROOT=/tmp/uxp MINOS_DEV_LEASE=1 uxp-mcp-bridge \
      | grep -q '"name":"fabric.proc.list"'
    """)
  '' + pkgs.lib.optionalString heavy ''

    # Both sessions are offered; cosmic-greeter preselects the first name in sort order.
    machine.succeed("test -f ${sessions}/cosmic.desktop")
    machine.succeed("test -f ${sessions}/minos-agentshell.desktop")
    machine.succeed("grep -h '^Name=' ${sessions}/*.desktop | LC_ALL=C sort | head -n1 | grep -qx 'Name=COSMIC'")

    for app in ["firefox", "cosmic-store", "photocraft", "vectorcraft", "wordcraft", "pdfcraft"]:
        machine.succeed(f"command -v {app}")
        machine.succeed(f"grep -lE '^Exec=([^ ]*/)?{app}( |$)' ${apps}/*.desktop")
    # Chromium only hosts AgentShell and has no menu entry.
    machine.fail("test -e ${apps}/chromium-browser.desktop")

    # AgentShell's session target brings graphical-session.target up and down again.
    machine.succeed("loginctl enable-linger alice")
    machine.wait_for_unit("user@1000.service")
    machine.succeed("systemctl --user -M alice@ start minos-agentshell-session.target")
    machine.succeed("systemctl --user -M alice@ is-active graphical-session.target")
    machine.succeed("systemctl --user -M alice@ stop minos-agentshell-session.target")
    machine.wait_until_fails("systemctl --user -M alice@ is-active graphical-session.target")
    machine.fail("grep -aq yt-dlp $(command -v mpv)")

    machine.wait_for_unit("minos-firefox-policies.service")
    machine.succeed("jq -e .policies.DisableTelemetry /etc/firefox/policies/policies.json")
  '';
}
