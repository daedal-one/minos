# What rootless containers need from the base image. The tools (Podman, Distrobox) are in the
# dev-containers extension; an extension cannot write to /etc.
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.containers;

  # systemd-homed accounts are not in the NixOS configuration, so NixOS gives them no subordinate
  # IDs. Give every UID homed may use its own 65536 IDs, in the range that homed maps unchanged
  # into home directories (524288-1879048191); files with other owners cannot be stored there.
  homedMin = 60001;
  homedMax = 60513;
  subIds = pkgs.writeText "minos-homed-subids" (
    lib.concatMapStrings (
      uid: "${toString uid}:${toString (524288 + (uid - homedMin) * 65536)}:65536\n"
    ) (lib.range homedMin homedMax)
  );
in
{
  options.minos.containers.enable = lib.mkOption {
    type = lib.types.bool;
    default = config.minos.cosmic.enable;
    defaultText = lib.literalExpression "config.minos.cosmic.enable";
    description = "Prepare the system for rootless containers: subordinate IDs and /etc/containers.";
  };

  config = lib.mkIf cfg.enable {
    virtualisation.containers.enable = true;
    minos.features = [ "containers" ];

    # NixOS rewrites both files on every activation, for the accounts it knows.
    system.activationScripts.minosSubIds = lib.mkIf config.services.homed.enable {
      deps = [ "users" ];
      text = ''
        for f in /etc/subuid /etc/subgid; do
          cat ${subIds} >> "$f"
        done
      '';
    };
  };
}
