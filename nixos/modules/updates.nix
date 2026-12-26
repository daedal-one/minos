# MinOS Personal-UXP-Fabric OTA Update & Hardware Vault Escrow Module:
# - `minos-updater` CLI (`status`, `pull`, `gc`; `check` alias for `status`) discovering signed releases directly over
#   the personal UXP fabric (`uxp-agent` `home/os-repo` + `/uxp/dev/<peer>/fs/os`) and verifying
#   them strictly against the distinct `ML-DSA-65` OS Release Publisher key (`publisher.pub`,
#   cryptographically separate from the UXP Fabric Admin key) before locally PE-signing with the
#   machine's hardware-local Secure Boot `db.key`.
# - `minos-escrow-vault` + `minos-vault-escrow.{service,timer}` automatically escrowing the
#   on-device LUKS2 recovery key & Secure Boot PK/db fingerprints (`hardware-vault.json`) into the
#   user's personal UXP fabric (`home/.vault/hardware/<device_id>.json`) once paired.
{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.updates;
  system = pkgs.stdenv.hostPlatform.system;
  sandbox = import ../lib/sandbox.nix;
  bootPkg =
    if config.minos.bareMetal.bootPackage != null then
      config.minos.bareMetal.bootPackage
    else
      self.packages.${system}.uxp-boot;

  declarativeSourcesFile = pkgs.writeText "minos-declarative-update-sources.conf" (
    lib.concatStringsSep "\n" cfg.sources + "\n"
  );

  updaterBin = pkgs.writeShellScriptBin "minos-updater" ''
    set -euo pipefail
    export PATH="${
      lib.makeBinPath [
        bootPkg
        pkgs.sbsigntool
        pkgs.openssl
        pkgs.curl
        pkgs.coreutils
        pkgs.gnused
        pkgs.jq
        pkgs.util-linux
      ]
    }:$PATH"

    ACTION="''${1:-status}"
    shift || true

    STATE_DIR="${cfg.stateDir}"
    ESP_DIR="${cfg.espDir}"
    UXP_ROOT="${cfg.uxpRoot}"
    CHANNEL="${cfg.channel}"

    # Collect trusted ML-DSA-65 OS Release Publisher public keys (separate from UXP Fabric Admin keys)
    PUBKEY_ARGS=()
    ${lib.concatMapStringsSep "\n" (
      p: ''[ -r ${lib.escapeShellArg (toString p)} ] && PUBKEY_ARGS+=(--pubkey ${lib.escapeShellArg (toString p)})''
    ) cfg.publisherPublicKeys}
    for cand in \
      "$STATE_DIR/persist/current/etc/minos/publisher.pub" \
      "/etc/minos/publisher.pub"; do
      if [ -r "$cand" ]; then
        PUBKEY_ARGS+=(--pubkey "$cand")
      fi
    done

    if [ "''${#PUBKEY_ARGS[@]}" -eq 0 ]; then
      echo "minos-updater: no trusted OS publisher.pub found in $STATE_DIR/persist/current/etc/minos/publisher.pub" >&2
      exit 1
    fi

    # Optional extra update origins (empty by default: updates distribute natively over UXP fabric)
    SOURCE_ARGS=()
    for src_file in \
      "${declarativeSourcesFile}" \
      "$STATE_DIR/persist/current/etc/minos/update-sources.conf" \
      "/etc/minos/update-sources.conf"; do
      if [ -r "$src_file" ]; then
        while IFS= read -r line || [ -n "$line" ]; do
          trimmed="$(printf '%s' "$line" | sed 's/#.*//;s/^[[:space:]]*//;s/[[:space:]]*$//')"
          if [ -n "$trimmed" ]; then
            SOURCE_ARGS+=(--source "$trimmed")
          fi
        done < "$src_file"
      fi
    done

    mkdir -p /run/minos

    case "$ACTION" in
      status|--status|check|--check)
        if [ "''${1:-}" = "--cached" ]; then
          if [ -r /run/minos/update-status.json ]; then
            cat /run/minos/update-status.json
          elif [ -r "$STATE_DIR/cache/uxp/db/update-status.json" ]; then
            cat "$STATE_DIR/cache/uxp/db/update-status.json"
          else
            echo '{"status":"uninitialized"}'
          fi
        else
          exec uxp-boot check-update \
            --state "$STATE_DIR" \
            --uxp-root "$UXP_ROOT" \
            --channel "$CHANNEL" \
            "''${PUBKEY_ARGS[@]}" \
            "''${SOURCE_ARGS[@]}" \
            "$@"
        fi
        ;;
      pull|apply|--pull|--apply)
        exec uxp-boot pull-update \
          --state "$STATE_DIR" \
          --esp "$ESP_DIR" \
          --uxp-root "$UXP_ROOT" \
          --channel "$CHANNEL" \
          "''${PUBKEY_ARGS[@]}" \
          "''${SOURCE_ARGS[@]}" \
          "$@"
        ;;
      gc|--gc)
        exec uxp-boot gc --state "$STATE_DIR" "$@"
        ;;
      *)
        echo "Usage: minos-updater [status|pull|gc] [extra uxp-boot flags]" >&2
        exit 2
        ;;
    esac
  '';

  escrowVaultBin = pkgs.writeShellScriptBin "minos-escrow-vault" ''
    set -euo pipefail
    export PATH="${
      lib.makeBinPath [
        bootPkg
        pkgs.coreutils
      ]
    }:$PATH"
    mkdir -p /run/minos
    uxp-boot escrow-secrets --state "${cfg.stateDir}" "$@"
    if [ -r "${cfg.stateDir}/persist/current/var/lib/uxp/hardware-trust.json" ]; then
      install -m 0644 "${cfg.stateDir}/persist/current/var/lib/uxp/hardware-trust.json" /run/minos/hardware-trust.json
    fi
  '';
in
{
  options.minos.updates = {
    enable = lib.mkEnableOption "MinOS personal-UXP-fabric OTA update client, local Secure Boot re-signer, and hardware vault escrow";

    channel = lib.mkOption {
      type = lib.types.str;
      default = "stable";
      description = "Subscribed OS release channel (e.g. stable, testing, canary).";
    };

    sources = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = ''
        Optional additional repository paths or URLs. Empty by default because MinOS distributes
        updates directly through your personal UXP fabric (`uxp-agent` `home/os-repo` and
        `/uxp/dev/<peer>/fs/os`).
      '';
    };

    publisherPublicKeys = lib.mkOption {
      type = lib.types.listOf lib.types.path;
      default = config.minos.bareMetal.publisherPublicKeys;
      description = "Trusted ML-DSA-65 OS Release Publisher public keys (distinct from UXP Fabric Admin keys).";
    };

    autoStage = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Automatically delta-fetch, verify, locally PE-sign, and stage updates onto /boot in the background (reboot-only activation).";
    };

    interval = lib.mkOption {
      type = lib.types.str;
      default = "6h";
      description = "Systemd timer interval for background UXP fabric update checks.";
    };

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

    uxpRoot = lib.mkOption {
      type = lib.types.str;
      default = config.minos.uxp.mountPoint;
      description = "Mounted UXP root scanned alongside `/run/user/*/uxp-agent.sock` for fabric peer OS repositories.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [
      updaterBin
      escrowVaultBin
      bootPkg
    ];

    systemd.tmpfiles.rules = [
      "d /run/minos 0755 root users -"
    ];

    # Mirror non-secret hardware trust posture (`0644`) into `/run/minos/hardware-trust.json`
    # so `minos-launcher` and `cosmic-applet-uxp` can display Secure Boot + TPM2 + Vault Escrow status.
    systemd.services.minos-hardware-trust-sync = {
      description = "Publish non-secret MinOS Secure Boot & TPM2 hardware trust status to /run/minos";
      wantedBy = [ "multi-user.target" ];
      after = [ "mnt-state.mount" ];
      unitConfig.ConditionPathExists = "${cfg.stateDir}/persist/current/var/lib/uxp/hardware-trust.json";
      serviceConfig = sandbox.strict // {
        Type = "oneshot";
        RemainAfterExit = true;
        ReadWritePaths = "-/run/minos";
        ExecStart = "${pkgs.coreutils}/bin/install -D -m 0644 ${cfg.stateDir}/persist/current/var/lib/uxp/hardware-trust.json /run/minos/hardware-trust.json";
      };
    };

    # Automatically escrow `hardware-vault.json` (LUKS2 recovery key + Secure Boot PK/db digests)
    # into the user's UXP fabric (`home/.vault/hardware/<device_id>.json`) as soon as `uxp-agent` pairs.
    systemd.services.minos-vault-escrow = {
      description = "Escrow MinOS LUKS2 recovery key & Secure Boot fingerprints into personal UXP fabric";
      after = [ "mnt-state.mount" ];
      unitConfig.ConditionPathExists = "${cfg.stateDir}/persist/current/var/lib/uxp/hardware-vault.json";
      serviceConfig = sandbox.strict // {
        Type = "oneshot";
        # Connects to the agent sockets under /run/user, which belong to their users.
        ProtectHome = "read-only";
        CapabilityBoundingSet = "CAP_DAC_OVERRIDE CAP_DAC_READ_SEARCH";
        ReadWritePaths = [ "-${cfg.stateDir}" "-/run/minos" ];
        ExecStart = "${escrowVaultBin}/bin/minos-escrow-vault";
      };
    };

    systemd.timers.minos-vault-escrow = {
      description = "Periodic retry for UXP hardware vault escrow until enrolled";
      wantedBy = [ "timers.target" ];
      timerConfig = {
        OnBootSec = "1m";
        OnUnitActiveSec = "5m";
        Persistent = true;
      };
    };

    systemd.services.minos-updater = {
      description = "MinOS UXP Fabric OTA Update Check, ML-DSA-65 Verifier & Local Secure Boot Stager";
      after = [
        "network-online.target"
        "boot.mount"
        "mnt-state.mount"
      ];
      wants = [ "network-online.target" ];
      unitConfig.ConditionPathExists = "${cfg.stateDir}/cache/uxp/db/watermark.json";
      serviceConfig = sandbox.updateState // {
        Type = "oneshot";
        ProtectHome = "read-only";
        PrivateNetwork = false;
        IPAddressDeny = "";
        RestrictAddressFamilies = "AF_UNIX AF_INET AF_INET6 AF_NETLINK";
        ReadWritePaths = [ "-${cfg.stateDir}" "-${cfg.espDir}" "-/run/minos" ];
        ExecStart = "${updaterBin}/bin/minos-updater ${if cfg.autoStage then "pull" else "check"}";
      };
    };

    systemd.timers.minos-updater = {
      description = "Periodic MinOS UXP fabric OTA update check";
      wantedBy = [ "timers.target" ];
      timerConfig = {
        OnBootSec = "5m";
        OnUnitActiveSec = cfg.interval;
        RandomizedDelaySec = "15m";
        Persistent = true;
      };
    };

    # Allow active local wheel desktop users (`cosmic-applet-uxp` and `minos-launcher`) to trigger
    # `minos-updater.service` and `minos-vault-escrow.service` without a modal root password prompt.
    security.polkit.extraConfig = lib.mkIf config.security.polkit.enable ''
      polkit.addRule(function(action, subject) {
        if (action.id == "org.freedesktop.systemd1.manage-units" &&
            (action.lookup("unit") == "minos-updater.service" ||
             action.lookup("unit") == "minos-vault-escrow.service") &&
            subject.isInGroup("wheel") &&
            subject.active) {
          return polkit.Result.YES;
        }
      });
    '';
  };
}
