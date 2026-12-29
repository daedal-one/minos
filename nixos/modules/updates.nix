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

    # Extra sources for one computer. New setups use `minos repo add`.
    SOURCE_ARGS=(--repositories ${config.minos.repositoriesFile})
    if [ -r /etc/minos/update-sources.conf ]; then
      while IFS= read -r line || [ -n "$line" ]; do
        trimmed="$(printf '%s' "$line" | sed 's/#.*//;s/^[[:space:]]*//;s/[[:space:]]*$//')"
        if [ -n "$trimmed" ]; then
          SOURCE_ARGS+=(--source "$trimmed")
        fi
      done < /etc/minos/update-sources.conf
    fi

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
  updaterService = action: {
    description = "MinOS system update";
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
      ExecStart = "${updaterBin}/bin/minos-updater ${action}";
    };
  };

  updateNotice = pkgs.writeShellApplication {
    name = "minos-update-notice";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.gnused
      pkgs.inotify-tools
      pkgs.jq
      pkgs.libnotify
    ];
    text = ''
      status=/run/minos/update-status.json
      told="$STATE_DIRECTORY/told"
      sender="$RUNTIME_DIRECTORY/sender"
      shown="$RUNTIME_DIRECTORY/id"
      echo 0 > "$shown"
      running=$(tr ' ' '\n' < /proc/cmdline | sed -n 's/^minos\.gen=//p')

      # Runs in the background until the notification is clicked, dismissed or replaced.
      announce() {
        exec 3< <(exec notify-send --app-name=MinOS --icon=software-update-available-symbolic \
          --print-id --replace-id="$(cat "$shown")" --action=default="Open Settings" "$1" "$2")
        echo "$!" > "$sender"
        read -r id <&3
        echo "$id" > "$shown"
        echo "$1" > "$told"
        if read -r _ <&3; then
          # Services do not have the PATH of the desktop, and Settings starts other programs.
          /run/current-system/sw/bin/systemd-run --user --collect \
            --setenv=PATH=/run/wrappers/bin:/run/current-system/sw/bin \
            /run/current-system/sw/bin/cosmic-settings updates
        fi
      }

      # The status file is replaced on every check.
      while read -r _; do
        [ -r "$status" ] || continue
        read -r staged available < <(jq -r '"\(.staged_generation // 0) \(.available_generation // 0)"' "$status")
        if [ "$staged" -gt "''${running:-0}" ]; then
          title="MinOS version $staged is ready"
          body="It starts at the next restart."
        elif ${lib.boolToString (!cfg.autoStage)} && [ "$available" -gt "''${running:-0}" ]; then
          title="MinOS version $available is available"
          body="Download it in Settings."
        else
          continue
        fi
        if [ -r "$told" ] && [ "$(cat "$told")" = "$title" ]; then
          continue
        fi
        if [ -r "$sender" ]; then
          kill "$(cat "$sender")" 2>/dev/null || true
        fi
        announce "$title" "$body" &
      done < <(echo; exec inotifywait --quiet --monitor --event moved_to --format x /run/minos)
    '';
  };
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
        `https://` addresses or folders to ask for MinOS updates and extensions, after the user's
        own devices.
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
    minos.cli.commands = {
      update = {
        summary = "Update the system";
        order = 20;
        defaultAction = "install";
        actions = {
          install = {
            summary = "Download the newest version; it starts at the next restart";
            run = "${updaterBin}/bin/minos-updater pull";
            root = true;
          };
          check = {
            summary = "Look for a newer version without downloading it";
            run = "${updaterBin}/bin/minos-updater check";
            root = true;
          };
          clean = {
            summary = "Delete files of versions that are no longer kept";
            run = "${updaterBin}/bin/minos-updater gc";
            root = true;
          };
        };
      };
      disk.summary = lib.mkDefault "Recovery key of the encrypted disk";
      disk.actions.escrow = {
        summary = "Save the recovery key to your own UXP devices";
        run = "${escrowVaultBin}/bin/minos-escrow-vault";
        root = true;
      };
    };

    environment.systemPackages = [
      updaterBin
      escrowVaultBin
      bootPkg
    ];

    systemd.tmpfiles.rules = [
      "d /run/minos 0755 root users -"
    ];

    # Mirror non-secret hardware trust posture (`0644`) into `/run/minos/hardware-trust.json`
    # so Settings can display Secure Boot + TPM2 + Vault Escrow status.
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

    systemd.services.minos-updater = updaterService (if cfg.autoStage then "pull" else "check");
    # "Download" in Settings.
    systemd.services.minos-update-install = updaterService "pull";

    # One notification per version, for whoever is logged in. A click opens Settings.
    systemd.user.services.minos-update-notice = {
      description = "Tell the user about new versions of MinOS";
      wantedBy = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
      unitConfig.ConditionUser = "!@system";
      serviceConfig = {
        StateDirectory = "minos-update-notice";
        RuntimeDirectory = "minos-update-notice";
        ExecStart = lib.getExe updateNotice;
        Restart = "on-failure";
        RestartSec = 5;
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

    # Allow active local wheel desktop users (Settings, `uxp-approve`, `minos-launcher`) to start
    # `minos-updater.service`, `minos-update-install.service` and `minos-vault-escrow.service` without a modal root password prompt.
    security.polkit.extraConfig = lib.mkIf config.security.polkit.enable ''
      polkit.addRule(function(action, subject) {
        if (action.id == "org.freedesktop.systemd1.manage-units" &&
            (action.lookup("unit") == "minos-updater.service" ||
             action.lookup("unit") == "minos-update-install.service" ||
             action.lookup("unit") == "minos-vault-escrow.service") &&
            subject.isInGroup("wheel") &&
            subject.active) {
          return polkit.Result.YES;
        }
      });
    '';
  };
}
