# Fingerprint unlock for the COSMIC lock screen.
#
# The first login after boot always needs the password: it unlocks the encrypted home, and a
# fingerprint reader only reports a match, not a key. cosmic-greeter asks for the password again
# after 5 wrong fingers or 24 hours.
{ config, lib, ... }:
let
  cfg = config.minos.fingerprint;
  sandbox = import ../lib/sandbox.nix;
in
{
  options.minos.fingerprint.enable = lib.mkEnableOption "fingerprint unlock on the lock screen";

  config = lib.mkIf cfg.enable (lib.mkMerge [
    {
      services.fprintd.enable = true;
      # NixOS would accept a finger in every PAM service, sudo and polkit included. The lock
      # screen talks to fprintd itself and needs none of them.
      services.fprintd.enablePam = false;

      # Enrolling or deleting a finger needs the password each time (upstream keeps the
      # authorization for minutes), so a program running as the user cannot add its own.
      security.polkit.extraConfig = ''
        polkit.addRule(function(action, subject) {
          if (action.id == "net.reactivated.fprint.device.enroll") {
            return subject.local && subject.active ? polkit.Result.AUTH_SELF : polkit.Result.NO;
          }
        });
      '';
    }

    # Enrolled fingers live on the encrypted state volume; the root is a tmpfs.
    (lib.mkIf config.minos.bareMetal.enable {
      systemd.services.minos-fingerprint-state = {
        description = "Prepare the persistent fingerprint directory";
        unitConfig = {
          DefaultDependencies = false;
          RequiresMountsFor = "/mnt/state";
        };
        serviceConfig = sandbox.early // {
          Type = "oneshot";
          RemainAfterExit = true;
          ReadWritePaths = "/mnt/state";
        };
        script = "install -d -m 0700 /mnt/state/fprint";
      };
      # nofail: without the mount there is no fingerprint unlock, only the password.
      fileSystems."/var/lib/fprint" = {
        device = "/mnt/state/fprint";
        fsType = "none";
        options = [
          "bind"
          "nofail"
          "x-systemd.before=local-fs.target"
          "x-systemd.requires=minos-fingerprint-state.service"
        ];
      };
      systemd.services.fprintd.unitConfig.RequiresMountsFor = "/var/lib/fprint";
    })
  ]);
}
