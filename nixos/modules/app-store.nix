# COSMIC Store with Flatpak and Flathub.
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.appStore;
  sandbox = import ../lib/sandbox.nix;

  # Applied over every app's manifest. Precedence, later wins: this file, a system override for
  # one app, the user's global override, the user's override for one app.
  override = pkgs.writeText "minos-flatpak-override" (
    lib.generators.toINI { } {
      Context = {
        # host:reset drops every file system grant of the manifest, not only the whole-tree ones.
        filesystems = "!host:reset;xdg-download;";
        sockets = "!x11;!fallback-x11;!session-bus;!system-bus;!ssh-auth;!gpg-agent;!pcsc;!inherit-wayland-socket;";
        devices = "dri;!all;!input;!usb;!kvm;!shm;";
        features = "!devel;!bluetooth;!canbus;";
      };
      # Names a manifest may ask for that lead out of the sandbox.
      "Session Bus Policy" = {
        "org.freedesktop.Flatpak" = "none";
        "org.freedesktop.impl.portal.PermissionStore" = "none";
        "org.freedesktop.secrets" = "none";
        "org.freedesktop.systemd1" = "none";
        "org.gtk.vfs.*" = "none";
      };
      "System Bus Policy"."org.freedesktop.systemd1" = "none";
    }
  );
in
{
  options.minos.appStore = {
    enable = lib.mkEnableOption "COSMIC Store with Flatpak applications";
    flathub = {
      enable = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = "Add the Flathub remote (system-wide) once the network is up.";
      };
      url = lib.mkOption {
        type = lib.types.str;
        default = "https://dl.flathub.org/repo/flathub.flatpakrepo";
        description = "Flatpak repository file of the Flathub remote.";
      };
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [
    {
      services.flatpak.enable = true;
      xdg.portal.enable = true;
      appstream.enable = true;
      environment.systemPackages = [ pkgs.cosmic-store ];
      # Put back at every boot.
      systemd.tmpfiles.rules = [
        "d /var/lib/flatpak/overrides 0755 root root -"
        "L+ /var/lib/flatpak/overrides/global - - - - ${override}"
      ];
    }

    (lib.mkIf cfg.flathub.enable {
      # Not Type=oneshot: an offline boot must not hold back multi-user.target while retrying.
      systemd.services.minos-flathub = {
        description = "Add the Flathub Flatpak remote";
        wantedBy = [ "multi-user.target" ];
        wants = [ "network-online.target" ];
        after = [ "network-online.target" ];
        path = [ config.services.flatpak.package pkgs.gnugrep ];
        unitConfig = {
          StartLimitIntervalSec = 0;
          RequiresMountsFor = "/var/lib/flatpak";
        };
        serviceConfig = sandbox.strict // {
          PrivateNetwork = false;
          IPAddressDeny = "";
          RestrictAddressFamilies = "AF_UNIX AF_INET AF_INET6 AF_NETLINK";
          StateDirectory = "flatpak";
          ReadWritePaths = "-/var/lib/flatpak-cache";
          Type = "exec";
          Restart = "on-failure";
          RestartSec = 30;
          RestartSteps = 5;
          RestartMaxDelaySec = "15min";
        };
        script = ''
          if ! flatpak remotes --system --columns=name | grep -qx flathub; then
            flatpak remote-add --system --if-not-exists flathub ${lib.escapeShellArg cfg.flathub.url}
          fi
          # Catalogue for COSMIC Store; it also refreshes this itself.
          flatpak update --system --appstream flathub || true
        '';
      };
    })

    # Bare metal has a tmpfs root. Apps live on the state partition, outside persist/current so
    # that update checkpoints do not copy them and an OS rollback does not revert them.
    (lib.mkIf config.minos.bareMetal.enable {
      systemd.services.minos-flatpak-state = {
        description = "Create the persistent Flatpak directories";
        unitConfig = {
          DefaultDependencies = false;
          RequiresMountsFor = "/mnt/state";
        };
        serviceConfig = sandbox.early // {
          Type = "oneshot";
          RemainAfterExit = true;
          ReadWritePaths = "/mnt/state";
        };
        script = ''
          install -d -m 0755 /mnt/state/flatpak
          install -d -m 1777 /mnt/state/flatpak-cache
        '';
      };
      fileSystems =
        lib.genAttrs [ "/var/lib/flatpak" "/var/lib/flatpak-cache" ] (target: {
          device = "/mnt/state/${baseNameOf target}";
          fsType = "none";
          # nofail: a broken state directory must not drop the boot into emergency mode.
          options = [
            "bind"
            "nofail"
            "x-systemd.before=local-fs.target"
            "x-systemd.requires=minos-flatpak-state.service"
          ];
        });
      # Downloads for system installs default to /var/tmp, which is RAM on a tmpfs root.
      environment.sessionVariables.FLATPAK_SYSTEM_CACHE_DIR = "/var/lib/flatpak-cache";
    })
  ]);
}
