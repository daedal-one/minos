# MinOS Per-Machine Configuration, Signed UKI Addons (`minos-kargs`), and System Extensions (`minos-ext`).
# See docs/machine-customization.md for the full design and security invariants.
{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.machineConfig;
  system = pkgs.stdenv.hostPlatform.system;
  sandbox = import ../lib/sandbox.nix;
  bootPkg =
    if (config.minos.bareMetal.bootPackage or null) != null then
      config.minos.bareMetal.bootPackage
    else
      self.packages.${system}.uxp-boot;
  bootBin = "${bootPkg}/bin/uxp-boot";

  efiArch =
    if pkgs.stdenv.hostPlatform.isx86_64 then
      "x64"
    else if pkgs.stdenv.hostPlatform.isAarch64 then
      "aa64"
    else
      "x64";
  # Addons MUST be built with `addon*.efi.stub`, not `linux*.efi.stub`.
  addonStub = "${pkgs.systemd}/lib/systemd/boot/efi/addon${efiArch}.efi.stub";

  minosKargsBin = pkgs.writeShellScriptBin "minos-kargs" ''
    set -euo pipefail
    export PATH="${
      lib.makeBinPath [
        bootPkg
        pkgs.systemdUkify
        pkgs.sbsigntool
        pkgs.coreutils
      ]
    }:$PATH"
    ACTION="''${1:-list}"
    shift || true
    exec "${bootBin}" kargs "$ACTION" \
      --state "${cfg.stateDir}" \
      --esp "${cfg.espDir}" \
      --ukify "${pkgs.systemdUkify}/bin/ukify" \
      --stub "${addonStub}" \
      "$@"
  '';

  minosExtBin = pkgs.writeShellScriptBin "minos-ext" ''
    set -euo pipefail
    export PATH="${
      lib.makeBinPath [
        bootPkg
        pkgs.coreutils
      ]
    }:$PATH"
    ACTION="''${1:-list}"
    shift || true
    exec "${bootBin}" ext "$ACTION" --state "${cfg.stateDir}" "$@"
  '';

  # Systemd generator reading `/run/uxp/active-extensions.json` (written by initrd after
  # actually mounting the verified extension EROFS layers) so initrd and stage 2 never drift.
  minosExtGenerator = pkgs.writeShellScript "minos-ext-generator" ''
    set -eu
    NORMAL_DIR="''${1:-/run/systemd/system}"
    ACTIVE_FILE="/run/uxp/active-extensions.json"
    if [ -r "$ACTIVE_FILE" ]; then
      if ! "${bootBin}" ext activate \
        --state "${cfg.stateDir}" \
        --active-file "$ACTIVE_FILE" \
        --run-ext-dir /run/minos-ext \
        --systemd-unit-dir "$NORMAL_DIR" \
        --udev-rules-dir /run/udev/rules.d \
        --dbus-policies-dir /run/dbus-1/system.d; then
        echo "minos-ext-generator: failed to activate extensions from $ACTIVE_FILE" >&2
      fi
    fi
  '';
in
{
  options.minos.features = lib.mkOption {
    type = lib.types.listOf lib.types.str;
    default = [ ];
    description = "Features of this image that an extension can require, listed in /etc/minos-features.";
  };

  options.minos.machineConfig = {
    enable = lib.mkEnableOption "MinOS persistent per-machine /etc config, minos-kargs, and minos-ext";

    stateDir = lib.mkOption {
      type = lib.types.str;
      default = "/mnt/state";
      description = "Persistent state partition mount point.";
    };

    espDir = lib.mkOption {
      type = lib.types.str;
      default = "/boot";
      description = "EFI System Partition mount point.";
    };
  };

  config = lib.mkMerge [
    { environment.etc."minos-features".text = lib.concatLines config.minos.features; }
    (lib.mkIf cfg.enable {
    # Leave single-file per-machine /etc entries unmanaged by NixOS's /etc/static so:
    # 1. Initrd (`uxp-boot initrd-mount`) restores them into `/sysroot/etc` before `switch-root`
    #    (so PID 1, NetworkManager, and systemd-vconsole-setup see them from boot start).
    # 2. `systemd-hostnamed`, `systemd-timedated`, and `systemd-localed` can atomically rename()
    #    them at runtime without EBUSY, while `minos-machine-config-sync` persists edits back.
    networking.hostName = lib.mkForce "";
    time.timeZone = lib.mkForce null;
    i18n.defaultLocale = lib.mkForce "";
    i18n.supportedLocales = lib.mkDefault [ "all" ];
    environment.etc."locale.conf".enable = lib.mkForce false;
    environment.etc."vconsole.conf".enable = lib.mkForce false;

    # Expose extension binaries *after* base OS /run/current-system/sw/bin so base OS always wins.
    environment.extraInit = ''
      export PATH="$PATH:/run/minos-ext/bin"
      export XDG_DATA_DIRS="''${XDG_DATA_DIRS:-/run/current-system/sw/share}:/run/minos-ext/share"
    '';

    # Register generator via NixOS's `systemd.generators` (avoiding collision with NixOS's
    # `/etc/systemd/system-generators` directory symlink).
    systemd.generators.minos-ext-generator = minosExtGenerator;

    environment.systemPackages = [
      minosKargsBin
      minosExtBin
    ];

    # Watch runtime edits made via hostnamectl / timedatectl / localectl / COSMIC Settings
    # and persist them atomically back into /mnt/state/persist/current/etc/.
    systemd.paths.minos-machine-config-sync = {
      description = "Watch MinOS per-machine /etc files for changes";
      wantedBy = [ "multi-user.target" ];
      pathConfig = {
        PathModified = [
          "/etc/hostname"
          "/etc/localtime"
          "/etc/locale.conf"
          "/etc/vconsole.conf"
        ];
      };
    };

    systemd.services.minos-machine-config-sync = {
      description = "Persist runtime MinOS per-machine /etc changes to /mnt/state";
      after = [ "mnt-state.mount" ];
      unitConfig.RequiresMountsFor = cfg.stateDir;
      serviceConfig = sandbox.strict // {
        Type = "oneshot";
        ReadWritePaths = [ "${cfg.stateDir}/persist/current/etc" ];
        ExecStart = "${bootBin} machine-config sync --state ${cfg.stateDir} --etc /etc";
      };
    };
    })
  ];
}
