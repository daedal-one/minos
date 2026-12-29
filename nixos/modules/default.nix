{ self, craftInputs }:
{
  imports = [
    (import ./cosmic.nix { inherit self; })
    (import ./agentshell.nix { inherit self; })
    (import ./approval-screen.nix { inherit self; })
    (import ./key-service.nix { inherit self; })
    (import ./craft-apps.nix { inherit craftInputs; })
    (import ./uxp-desktop.nix { inherit self; })
    (import ./minosd.nix { inherit self; })
    (import ./updates.nix { inherit self; })
    (import ./bare-metal.nix { inherit self; })
    (import ./machine-config.nix { inherit self; })
    ./boot-splash.nix
    ./app-store.nix
    ./base-tools.nix
    ./browser.nix
    ./cli.nix
    ./containers.nix
    ./dev-tools.nix
    ./fingerprint.nix
    ./repositories.nix
    ./selinux
  ];
}
