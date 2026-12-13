{ self, craftInputs }:
{
  imports = [
    (import ./cosmic.nix { inherit self; })
    (import ./craft-apps.nix { inherit craftInputs; })
    (import ./uxp-desktop.nix { inherit self; })
    ./bare-metal.nix
  ];
}
