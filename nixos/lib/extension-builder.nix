# Pure-Nix helper for building a MinOS System Extension bundle (store-paths closure + exports.json)
# ready for `uxp-boot ext publish` (Spec 3 of docs/machine-customization.md).
{
  pkgs,
  lib,
  name,
  packages,
  exports ? { },
}:
let
  closure = pkgs.closureInfo { rootPaths = packages; };
  exportsJson = pkgs.writeText "minos-ext-${name}-exports.json" (builtins.toJSON exports);
in
pkgs.runCommand "minos-ext-bundle-${name}" { } ''
  mkdir -p "$out"
  cp "${closure}/store-paths" "$out/store-paths"
  cp "${exportsJson}" "$out/exports.json"
''
