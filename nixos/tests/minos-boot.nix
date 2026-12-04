{ pkgs, self }:
pkgs.testers.nixosTest {
  name = "minos-boot";

  nodes.machine =
    { ... }:
    {
      imports = [ self.nixosModules.default ];

      minos.cosmic.enable = true;
      minos.uxp.enable = true;
      # Craft apps can be toggled on in full integration runs; keep VM test fast by default.
      minos.craftApps.enable = false;

      users.users.alice = {
        isNormalUser = true;
        extraGroups = [ "wheel" "video" "audio" ];
      };
    };

  testScript = ''
    machine.wait_for_unit("multi-user.target")

    # Verify all three MinOS binaries are installed and executable
    machine.succeed("command -v uxp-mcp-bridge")
    machine.succeed("command -v minos-launcher")
    machine.succeed("command -v cosmic-applet-uxp")

    # Verify COSMIC panel applet desktop entry is registered for zero-patch discovery
    machine.succeed("test -f /run/current-system/sw/share/applications/com.minos.CosmicAppletUxp.desktop")

    # Smoke-test uxp-mcp-bridge MCP JSON-RPC initialize + tools/list + fabric monitoring over /tmp/uxp
    machine.succeed("""
      mkdir -p /tmp/uxp/dev/builder/ipc/proc /tmp/uxp/dev/watch/sys
      echo "88%" > /tmp/uxp/dev/watch/sys/battery
      echo "running (90%)" > /tmp/uxp/dev/builder/ipc/proc/nix-build-1

      printf '%s\n%s\n' \
        '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
      | UXP_ROOT=/tmp/uxp MINOS_DEV_LEASE=1 uxp-mcp-bridge \
      | grep -q '"name":"fabric.proc.list"'
    """)
  '';
}
