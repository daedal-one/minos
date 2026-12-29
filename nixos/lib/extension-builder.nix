# Pure-Nix helper for building a MinOS System Extension bundle (store-paths closure, exports.json and
# metadata.json) for `scripts/publish-extension.sh --bundle` (Spec 3 of docs/machine-customization.md).
#
# Every command in the packages' bin/ and every manual page is exported; `exports` adds the other
# fields. Whatever store path `exports` names becomes part of the extension.
{
  pkgs,
  lib,
  name,
  summary,
  packages,
  # Packages whose manual pages to add, for tools that come wrapped.
  manPackages ? [ ],
  # Names of base-image features (`minos.features`).
  requires ? [ ],
  exports ? { },
}:
let
  commands = pkgs.buildEnv {
    name = "minos-ext-${name}";
    paths = map lib.getBin packages;
    pathsToLink = [ "/bin" ];
  };
  manual = pkgs.buildEnv {
    name = "minos-ext-${name}-man";
    paths = map lib.getMan (packages ++ manPackages);
    pathsToLink = [ "/share/man" ];
    ignoreCollisions = true;
  };
  otherExports = pkgs.writeText "minos-ext-${name}-exports.json" (builtins.toJSON exports);
  closure = pkgs.closureInfo { rootPaths = [ commands manual otherExports ]; };

  # nixpkgs writes "A or B" as a compound license.
  spdx = l:
    if l ? licenses then
      "(${lib.concatMapStringsSep " ${l.operator} " spdx l.licenses})"
    else
      l.spdxId or "LicenseRef-${l.shortName or "unknown"}";
  licenses = lib.unique (
    lib.concatMap (p: map spdx (lib.toList (p.meta.license or [ ]))) (packages ++ manPackages)
  );
  metadata = pkgs.writeText "minos-ext-${name}-metadata.json" (builtins.toJSON {
    inherit summary requires;
    # The nixpkgs revision that all the tools come from.
    version = lib.version;
    license = lib.concatStringsSep " AND " (lib.sort lib.lessThan licenses);
  });
in
pkgs.runCommand "minos-ext-bundle-${name}" { nativeBuildInputs = [ pkgs.jq ]; } ''
  mkdir -p "$out"
  cp "${closure}/store-paths" "$out/store-paths"
  cp "${metadata}" "$out/metadata.json"
  list() { find "$@" | sort | jq -R . | jq -s .; }
  # Hidden files are the originals behind nixpkgs' wrapper scripts. Translated pages
  # (share/man/<language>) are left out.
  list "${commands}/bin/" -mindepth 1 -maxdepth 1 -not -name '.*' > bin.json
  list -L "${manual}/share/man/" -mindepth 2 -maxdepth 2 -type f -path '*/man[0-9]*/*' > man.json
  jq -n --slurpfile other "${otherExports}" --slurpfile bin bin.json --slurpfile man man.json \
    '$other[0] + { bin: $bin[0], man: $man[0] }' > "$out/exports.json"
''
