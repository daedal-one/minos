# Where the system and its extensions come from, and who may sign them (docs/minos-command.md).
# The list is part of the signed image and of its initrd, so a signed update replaces it.
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.repositories;
in
{
  options.minos.repositories = lib.mkOption {
    default = { };
    description = "Repositories that this image knows.";
    type = lib.types.attrsOf (
      lib.types.submodule {
        options = {
          sources = lib.mkOption {
            type = lib.types.listOf lib.types.str;
            description = ''
              `https://` addresses or folders. `fabric:` stands for the user's own devices, which
              are always asked first.
            '';
          };
          provides = lib.mkOption {
            type = lib.types.listOf (lib.types.enum [ "system" "extensions" ]);
            default = [ "extensions" ];
            description = "What its keys may sign.";
          };
          keyFiles = lib.mkOption {
            type = lib.types.listOf lib.types.path;
            default = [ ];
            description = ''
              ML-DSA-65 public keys (`publisher.pub`). To replace the key of `minos`, first release a
              generation with both keys, then sign the next one with the new key. While `minos` has
              none, the key stored when MinOS was installed counts.
            '';
          };
        };
      }
    );
  };

  options.minos.repositoriesFile = lib.mkOption {
    type = lib.types.path;
    internal = true;
    readOnly = true;
    default = pkgs.writeText "minos-repositories.json" (
      builtins.toJSON {
        repositories = lib.mapAttrsToList (name: r: {
          inherit name;
          inherit (r) sources provides;
          keys = map (f: lib.trim (builtins.readFile f)) r.keyFiles;
        }) cfg;
      }
    );
  };

  config = {
    minos.repositories.minos = {
      sources = lib.mkDefault ([ "fabric:" ] ++ config.minos.updates.sources);
      provides = [ "system" "extensions" ];
      keyFiles = lib.mkDefault config.minos.updates.publisherPublicKeys;
    };
    environment.etc."minos-repositories.json".source = config.minos.repositoriesFile;
  };
}
