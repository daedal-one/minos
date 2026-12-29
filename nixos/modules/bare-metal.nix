# MinOS bare-metal NixOS module:
# - Two-partition GPT layout (1 GiB FAT32 ESP + LUKS2 XFS reflink=1 state)
# - Verified initrd store mounting via uxp-boot + @uxp-casd (OverlayFS over EROFS::FUSE)
# - First-boot TPM2 PCR 7 sealing, only when Secure Boot is enforcing with this machine's keys
# - systemd-boot with editor disabled, boot counting, and minos-bless-boot
# - systemd-homed per-user LUKS2 encrypted home profiles + graphical COSMIC first-boot account setup
{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.bareMetal;
  system = pkgs.stdenv.hostPlatform.system;
  sandbox = import ../lib/sandbox.nix;
  bootBin =
    if cfg.bootPackage != null then
      "${cfg.bootPackage}/bin/uxp-boot"
    else
      "${self.packages.${system}.uxp-boot}/bin/uxp-boot";
  pubkeyArgs = lib.concatMapStringsSep " " (p: "--pubkey ${p}") cfg.publisherPublicKeys;

  minosLauncherPkg = self.packages.${system}.minos-launcher;
  uxpAgentPkg =
    if (config.minos.uxp.fabric.enable or false) && (config.minos.uxp.fabric.agentPackage or null) != null then
      config.minos.uxp.fabric.agentPackage
    else
      self.packages.${system}.uxp-agent or null;
  uxpListenPort = toString (config.minos.uxp.fabric.listenPort or 7443);

  minosFirstbootGui = pkgs.writeShellScriptBin "minos-firstboot-gui" ''
    export XDG_SESSION_TYPE=wayland
    export XCURSOR_THEME="''${XCURSOR_THEME:-Pop}"
    export MINOS_FIRST_BOOT=1
    ${minosLauncherPkg}/bin/minos-launcher --first-boot
    rc=$?
    # Terminate the ephemeral cosmic-comp compositor so greetd transitions straight to cosmic-greeter.
    kill -TERM "$PPID" 2>/dev/null || true
    exit "$rc"
  '';

  cosmicFallbackThemes = pkgs.runCommand "minos-firstboot-cosmic-themes" { } ''
    mkdir -p "$out/share"
    cp -rL "${pkgs.cosmic-settings}/share/cosmic" "$out/share/cosmic"
  '';

  minosFirstbootSession = pkgs.writeShellScript "minos-firstboot-session" ''
    export XDG_SESSION_TYPE=wayland
    export XCURSOR_THEME="''${XCURSOR_THEME:-Pop}"
    export XDG_DATA_DIRS="${cosmicFallbackThemes}/share:${pkgs.cosmic-icons}/share''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
    export PATH="${
      lib.makeBinPath (
        [
          pkgs.cosmic-comp
          pkgs.wvkbd
          pkgs.procps
          pkgs.gawk
          minosFirstbootGui
          minosLauncherPkg
          pkgs.networkmanager
          pkgs.coreutils
        ]
        ++ lib.optional (uxpAgentPkg != null) uxpAgentPkg
      )
    }:$PATH"

    UXP_DIR="/run/minos-setup/home/uxp"
    SHARE_DIR="/run/minos-setup/home/share"
    COSMIC_MODE_DIR="/run/minos-setup/home/.config/cosmic/com.system76.CosmicTheme.Mode/v1"
    mkdir -p "$UXP_DIR" "$SHARE_DIR" /run/minos-setup/home/.config/minos "$COSMIC_MODE_DIR"
    chmod 0700 "$UXP_DIR" "$SHARE_DIR" /run/minos-setup/home/.config/minos /run/minos-setup/home/.config
    printf 'true' > "$COSMIC_MODE_DIR/is_dark"
    export UXP_CONFIG_DIR="$UXP_DIR"
    export UXP_SHARE_DIR="$SHARE_DIR"
    export UXP_AGENT_SOCKET="$UXP_DIR/uxp-agent.sock"
    export UXP_PAIRING_PEERS_FILE="/run/minos/uxp-pairing-peers"

    AGENT_PID=""
    cleanup() {
      if [ -n "$AGENT_PID" ]; then
        kill -TERM "$AGENT_PID" 2>/dev/null || true
        wait "$AGENT_PID" 2>/dev/null || true
      fi
    }
    trap cleanup EXIT INT TERM

    ${lib.optionalString (uxpAgentPkg != null) ''
      ${uxpAgentPkg}/bin/uxp-agent run \
        --config-dir "$UXP_DIR" \
        --share-dir "$SHARE_DIR" \
        --socket "$UXP_AGENT_SOCKET" \
        --listen "0.0.0.0:${uxpListenPort}" >/run/minos-setup/home/uxp-agent.log 2>&1 &
      AGENT_PID="$!"
    ''}

    # Route compositor & GUI output to the systemd journal instead of `/dev/tty1` so VT1 stays silent.
    ${pkgs.systemd}/bin/systemd-cat -t minos-firstboot \
      ${pkgs.dbus}/bin/dbus-run-session ${pkgs.cosmic-comp}/bin/cosmic-comp ${minosFirstbootGui}/bin/minos-firstboot-gui
  '';

  # Sealing policy and first-boot key cleanup live in `uxp-boot tpm2-seal` (unit-tested there).
  tpm2SealArgs = lib.concatStringsSep " " (
    [ "tpm2-seal" "--state" "/mnt/state" "--esp" "/boot" ]
    ++ lib.optional (!cfg.tpm2AutoUnlock) "--no-auto-unlock"
  );

  resealTpm2Bin = pkgs.writeShellScriptBin "minos-reseal-tpm2" ''
    set -euo pipefail
    if [ "$(id -u)" -ne 0 ]; then
      echo "Run as root: sudo minos-reseal-tpm2" >&2
      exit 1
    fi
    export PATH="${lib.makeBinPath [ pkgs.systemd pkgs.cryptsetup ]}:$PATH"
    exec ${bootBin} ${tpm2SealArgs} "$@"
  '';

  tomlFormat = pkgs.formats.toml { };
  normalGreetdToml = tomlFormat.generate "greetd-normal.toml" config.services.greetd.settings;
  firstbootGreetdToml = tomlFormat.generate "greetd-firstboot.toml" (
    config.services.greetd.settings
    // {
      initial_session = {
        user = "minos-setup";
        command = "${minosFirstbootSession}";
      };
    }
  );
  setupPending = "[ ! -e /mnt/state/persist/current/var/lib/minos/setup-complete ] && ! ls /var/lib/systemd/home/*.identity >/dev/null 2>&1";
  selectGreetdConfig = pkgs.writeShellScript "minos-select-greetd-config" ''
    set -euo pipefail
    if ${setupPending}; then
      ln -sfn ${firstbootGreetdToml} /run/minos-greetd.toml
    else
      ln -sfn ${normalGreetdToml} /run/minos-greetd.toml
    fi
  '';
in
{
  imports = [ (import ./boot-health.nix { inherit setupPending; }) ];

  options.minos.bareMetal = {
    enable = lib.mkEnableOption "MinOS bare-metal verified boot, two-partition storage, and encrypted home profiles";

    diskDevice = lib.mkOption {
      type = lib.types.str;
      default = "/dev/nvme0n1";
      description = "Target block device provisioned by systemd-repart when autoRepart is enabled.";
    };

    autoRepart = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Automatically partition diskDevice in initrd via systemd-repart (leave false when installing via minos-tik USB).";
    };

    publisherPublicKeys = lib.mkOption {
      type = lib.types.listOf lib.types.path;
      default = [ ];
      description = "List of trusted ML-DSA-65 OS Release Publisher public key files (distinct from UXP Fabric Admin keys).";
    };

    tpm2AutoUnlock = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Auto-unlock the main encrypted state partition at boot via TPM2 PCR 7 Secure Boot policy.";
    };

    enableRescueUki = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Include rescue recovery tooling (excluded from TPM2 auto-unlock) for manual repair.";
    };

    bootPackage = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = null;
      description = "Package providing bin/uxp-boot for initrd store mounting, boot blessing, and first-boot setup.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = lib.versionAtLeast config.boot.kernelPackages.kernel.version "6.9";
        message = "MinOS bare-metal requires Linux >= 6.9 for OverlayFS data-only lowerdir and FUSE passthrough.";
      }
      {
        assertion =
          (config.boot.kernelPackages.kernel.structuredConfig.FUSE_PASSTHROUGH or null) != lib.kernel.no;
        message = "MinOS bare-metal requires CONFIG_FUSE_PASSTHROUGH enabled in the kernel.";
      }
    ];

    # Kernel & initrd modules required for NVMe/USB/HID keyboards, FAT32 ESP, EROFS + loop + OverlayFS(::FUSE), LUKS2/XFS, zram, and TPM2.
    boot.initrd.availableKernelModules = [
      "nvme"
      "vmd"
      "ahci"
      "xhci_pci"
      "ehci_pci"
      "thunderbolt"
      "usb_storage"
      "sd_mod"
      "usbhid"
      "hid_generic"
      "hid_multitouch"
      "i2c_hid_acpi"
      "atkbd"
      "i8042"
      "vfat"
      "nls_cp437"
      "nls_iso8859_1"
      "loop"
      "erofs"
      "overlay"
      "fuse"
      "dm_crypt"
      "xfs"
      "zram"
      "tpm_tis"
      "tpm_crb"
      "efivarfs"
    ];
    boot.initrd.kernelModules = [
      "vfat"
      "nls_cp437"
      "nls_iso8859_1"
      "loop"
      "erofs"
      "overlay"
      "fuse"
      "dm_crypt"
      "xfs"
      "tpm_tis"
      "tpm_crb"
      "efivarfs"
    ];
    boot.kernelModules = [
      "loop"
      "erofs"
      "overlay"
      "fuse"
      "dm_crypt"
      "xfs"
      "zram"
      "tpm_tis"
      "tpm_crb"
    ];

    # Enforce strict DMA isolation against Thunderbolt/PCIe attacks on sleeping/docked devices.
    boot.kernelParams = [
      "iommu.strict=1"
      "minos.state=/mnt/state"
    ];

    # Swap lives in compressed RAM (zram); no swap partition on disk.
    zramSwap.enable = true;

    # systemd-initrd TPM2 + LUKS2 crypttab policy (`tpm2-device=auto` reads the PCR 7 mask from the LUKS2 token).
    boot.initrd.systemd.tpm2.enable = cfg.tpm2AutoUnlock;

    boot.initrd.systemd.storePaths = cfg.publisherPublicKeys ++ [ config.minos.repositoriesFile ];

    # Compress in independent blocks cut at content boundaries, so a small change to the initrd
    # leaves most of the compressed file, and therefore the update download, unchanged.
    boot.initrd.compressor = "zstd";
    boot.initrd.compressorArgs = [
      "-19"
      "-T4"
      "--rsyncable"
      "-B512K"
      "--zstd=ovlog=1"
    ];

    # Cap TPM 2.0 PCR 7 before cryptsetup or any rescue/emergency shell runs when booted with
    # `minos.rescue=1`, invalidating TPM2 PCR 7 auto-unlock regardless of bootloader PCR 11.
    boot.initrd.systemd.services.minos-rescue-cap-tpm2 = {
      description = "Cap TPM 2.0 PCR 7 in rescue mode to block sealed LUKS2 key access";
      unitConfig = {
        DefaultDependencies = false;
        ConditionKernelCommandLine = "minos.rescue=1";
      };
      wantedBy = [
        "sysinit.target"
        "rescue.target"
        "emergency.target"
        "cryptsetup-pre.target"
      ];
      after = [
        "systemd-modules-load.service"
        "tpm2.target"
      ];
      wants = [
        "systemd-modules-load.service"
      ];
      before = [
        "cryptsetup-pre.target"
        "systemd-cryptsetup@state.service"
        "minos-firstboot-luks.service"
        "rescue.target"
        "emergency.target"
      ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        ExecStart = "${bootBin} cap-tpm2-pcr --pcr 7";
      };
    };

    # MinOS does not run without a TPM 2.0 and Secure Boot: say so before anything unlocks the disk.
    # A modified system can skip this. What stops that one is the TPM, which keeps the disk locked.
    boot.initrd.systemd.services.minos-check-platform = {
      description = "Check for a TPM 2.0 and Secure Boot";
      wantedBy = [ "sysinit.target" ];
      # However it fails, the disk stays locked.
      requiredBy = [
        "systemd-cryptsetup@state.service"
        "minos-firstboot-luks.service"
      ];
      after = [ "systemd-modules-load.service" ];
      wants = [ "systemd-modules-load.service" ];
      before = [
        "cryptsetup-pre.target"
        "systemd-cryptsetup@state.service"
        "minos-firstboot-luks.service"
      ];
      unitConfig = {
        DefaultDependencies = false;
        ConditionKernelCommandLine = "!minos.rescue=1";
      };
      path = [
        pkgs.util-linux
        pkgs.coreutils
        config.boot.initrd.systemd.package
      ] ++ lib.optional config.boot.plymouth.enable config.boot.plymouth.package;
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        TimeoutStartSec = "infinity";
        StandardOutput = "journal+console";
        StandardError = "journal+console";
      };
      script = ''
        mountpoint -q /sys/firmware/efi/efivars || mount -t efivarfs efivarfs /sys/firmware/efi/efivars || true
        ${bootBin} check-platform && exit 0
        plymouth quit --wait 2>/dev/null || plymouth quit 2>/dev/null || true
        echo ""
        if ${bootBin} prepare-firmware-setup 2>/dev/null; then
          echo "Your data is safe (disk remained locked)."
          echo "Press Enter to open UEFI Firmware Settings now (restarting automatically in 10s)..."
        else
          echo "Your data is safe (disk remained locked)."
          echo "Press Enter to restart now and enable Secure Boot in UEFI Firmware Settings (restarting in 10s)..."
        fi
        rc=0
        read -r -t 10 </dev/console 2>/dev/null || rc=$?
        if [ "$rc" -ne 0 ] && [ "$rc" -le 128 ]; then
          sleep 10
        fi
        systemctl reboot --firmware-setup 2>/dev/null || systemctl reboot 2>/dev/null || systemctl --force reboot
        sleep infinity
      '';
    };

    boot.initrd.luks.devices."state" = {
      device = "/dev/disk/by-partlabel/MINOS-STATE";
      allowDiscards = true;
      crypttabExtraOpts = lib.optionals cfg.tpm2AutoUnlock [
        "tpm2-device=auto"
      ];
    };

    # Skip standard cryptsetup prompt on Boot #1 if `minos-firstboot-luks` already unlocked `/dev/mapper/state`
    # via the one-time USB->NVMe Secure Boot transition keyfile (use asDropin so we don't shadow cryptsetup-generator).
    boot.initrd.systemd.services."systemd-cryptsetup@state" = {
      overrideStrategy = "asDropin";
      unitConfig.ConditionPathExists = "!/dev/mapper/state";
    };

    boot.initrd.systemd.services.minos-firstboot-luks = {
      description = "Seamless Boot #1 LUKS2 transition unlock before first-boot TPM 2.0 PCR 7 sealing";
      wantedBy = [ "cryptsetup.target" ];
      before = [
        "systemd-cryptsetup@state.service"
        "cryptsetup.target"
      ];
      after = [
        "systemd-modules-load.service"
        "dev-disk-by\\x2dpartlabel-MINOS\\x2dESP.device"
        "dev-disk-by\\x2dpartlabel-MINOS\\x2dSTATE.device"
      ];
      wants = [
        "dev-disk-by\\x2dpartlabel-MINOS\\x2dESP.device"
        "dev-disk-by\\x2dpartlabel-MINOS\\x2dSTATE.device"
      ];
      unitConfig = {
        DefaultDependencies = false;
        ConditionPathExists = "!/dev/mapper/state";
      };
      path = [
        pkgs.util-linux
        pkgs.coreutils
        pkgs.cryptsetup
      ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
      };
      script = ''
        if grep -qw "minos.rescue=1" /proc/cmdline 2>/dev/null; then
          exit 0
        fi
        if [ ! -b /dev/disk/by-partlabel/MINOS-ESP ] || [ ! -b /dev/disk/by-partlabel/MINOS-STATE ]; then
          exit 0
        fi
        mkdir -p /run/minos-esp
        if mount -t vfat -o ro /dev/disk/by-partlabel/MINOS-ESP /run/minos-esp 2>/dev/null; then
          if [ -r /run/minos-esp/EFI/Linux/.firstboot-tpm2.key ]; then
            cryptsetup open --allow-discards \
              --key-file /run/minos-esp/EFI/Linux/.firstboot-tpm2.key \
              /dev/disk/by-partlabel/MINOS-STATE state || true
          fi
          umount /run/minos-esp 2>/dev/null || true
        fi
      '';
    };

    # Optional unattended first-boot partitioning (disabled by default; minos-tik formats explicitly).
    boot.initrd.systemd.repart = lib.mkIf cfg.autoRepart {
      enable = true;
      device = cfg.diskDevice;
    };
    systemd.repart.partitions = lib.mkIf cfg.autoRepart {
      "10-esp" = {
        Type = "esp";
        Format = "vfat";
        Label = "MINOS-ESP";
        SizeMinBytes = "1G";
        SizeMaxBytes = "1G";
      };
      "20-state" = {
        Type = "linux-generic";
        Format = "xfs";
        Label = "MINOS-STATE";
        Encrypt = if cfg.tpm2AutoUnlock then "tpm2" else "key-file";
        MakeDirectories = "/persist /persist/current /cache /cache/uxp /cache/uxp/db /cache/uxp/blobs /home";
      };
    };

    fileSystems."/boot" = {
      device = "/dev/disk/by-partlabel/MINOS-ESP";
      fsType = "vfat";
      options = [
        "fmask=0077"
        "dmask=0077"
      ];
    };

    fileSystems."/mnt/state" = {
      device = "/dev/mapper/state";
      fsType = "xfs";
      neededForBoot = true;
      options = [
        "noatime"
      ];
    };

    # Mount @uxp-casd FUSE layer, OverlayFS /sysroot/nix/store, and /persist bind mounts
    # right after systemd-fstab-generator mounts tmpfs `/sysroot` and XFS `/sysroot/mnt/state`.
    boot.initrd.systemd.services.uxp-boot = {
      description = "Verify MinOS generation, start @uxp-casd, and mount /sysroot/nix/store";
      wantedBy = [ "initrd-fs.target" ];
      before = [
        "initrd-fs.target"
        "initrd-parse-etc.service"
        "initrd-find-nixos-closure.service"
        "initrd-nixos-activation.service"
      ];
      after = [
        "systemd-modules-load.service"
        "sysroot.mount"
        "sysroot-mnt-state.mount"
        "systemd-cryptsetup@state.service"
        "minos-firstboot-luks.service"
      ];
      requires = [
        "sysroot.mount"
        "sysroot-mnt-state.mount"
      ];
      unitConfig = {
        DefaultDependencies = false;
        IgnoreOnIsolate = true;
        ConditionPathIsMountPoint = "!/sysroot/nix/store";
      };
      path = [
        pkgs.util-linux
        pkgs.coreutils
      ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = false;
        KillMode = "process";
        ExecStart = lib.concatStringsSep " " (
          [
            bootBin
            "initrd-mount"
            "--sysroot"
            "/sysroot"
            "--run-dir"
            "/run/uxp"
            "--repositories"
            config.minos.repositoriesFile
          ]
          ++ lib.optional (cfg.publisherPublicKeys != [ ]) pubkeyArgs
        );
      };
    };

    boot.initrd.systemd.services.initrd-find-nixos-closure = lib.mkIf (!config.system.nixos-init.enable) {
      after = [ "uxp-boot.service" ];
      requires = [ "uxp-boot.service" ];
    };

    # systemd-boot with editor disabled (no cmdline overrides) and automatic boot counting.
    boot.loader.systemd-boot = {
      enable = true;
      editor = false;
    };
    boot.loader.efi.canTouchEfiVariables = true;

    # On Boot #1 (before greetd or user onboarding begins), seal TPM 2.0 PCR 7 and wipe the temporary
    # transition keyslot + file. Until that works nobody can set up or log in, and each boot retries.
    systemd.services.minos-tpm2-firstboot-seal = {
      description = "Seal LUKS2 state volume to TPM 2.0 PCR 7 (Secure Boot required) and wipe transition key";
      wantedBy = [ "multi-user.target" ];
      requiredBy = [
        "greetd.service"
        "minos-setupd.service"
      ];
      before = [
        "greetd.service"
        "display-manager.service"
        "minos-setupd.service"
      ];
      after = [
        "boot.mount"
        "mnt-state.mount"
        "systemd-tmpfiles-setup.service"
      ];
      requires = [
        "boot.mount"
        "mnt-state.mount"
      ];
      unitConfig = {
        ConditionPathExists = "/boot/EFI/Linux/.firstboot-tpm2.key";
        ConditionKernelCommandLine = "!minos.rescue=1";
      };
      path = [
        pkgs.systemd
        pkgs.cryptsetup
      ];
      # Needs the disk, the TPM and the kernel's crypto API, so no PrivateDevices, ProtectClock
      # (which closes the device policy) or capability limit.
      serviceConfig = sandbox.restrict // {
        ProtectSystem = "strict";
        ProtectHome = true;
        ProtectControlGroups = true;
        ProtectKernelTunables = true;
        IPAddressDeny = "any";
        RestrictAddressFamilies = "AF_UNIX AF_NETLINK AF_ALG";
        SystemCallFilter = "@system-service @keyring";
        # The ESP's transition key, the vault record, and the cryptsetup locks under /run.
        ReadWritePaths = [ "/boot" "/mnt/state" "/run" ];
        Type = "oneshot";
        RemainAfterExit = true;
        StandardOutput = "journal+console";
        ExecStart = "${bootBin} ${tpm2SealArgs} --first-boot";
      };
    };

    # Mark booted generation permanent once boot-complete.target succeeds, and prune N-2.
    # Pulled in by systemd-bless-boot.service, which systemd generates for boot-counted entries, and
    # ordered after the target: merely being part of it would bless a boot whose checks fail.
    systemd.services.minos-bless-boot = {
      description = "Bless current MinOS boot generation and prune retired snapshots";
      wantedBy = [ "systemd-bless-boot.service" ];
      before = [ "systemd-bless-boot.service" ];
      after = [
        "boot-complete.target"
        "local-fs.target"
        "boot.mount"
        "mnt-state.mount"
      ];
      requires = [
        "boot-complete.target"
        "boot.mount"
        "mnt-state.mount"
      ];
      unitConfig.ConditionPathExists = "/mnt/state/cache/uxp/db/watermark.json";
      serviceConfig = sandbox.updateState // {
        ReadWritePaths = [ "-/mnt/state" "-/boot" "-/run/minos" ];
        Type = "oneshot";
        RemainAfterExit = true;
        ExecStart = "${bootBin} bless --state /mnt/state --esp /boot";
      };
    };

    # Per-user LUKS2 encrypted home images stored under /mnt/state/home (luksSuspend on sleep).
    services.homed.enable = true;
    services.homed.settings.Home = {
      DefaultStorage = "luks";
      DefaultFileSystemType = "ext4";
    };

    # systemd-homed allocates UIDs/GIDs in 60001..60513, above NixOS's default login.defs
    # UID_MAX (60000), which causes cosmic-greeter to filter homed accounts out of the user list.
    security.loginDefs.settings = {
      UID_MAX = lib.mkForce 60513;
      GID_MAX = lib.mkForce 60513;
    };

    # Ephemeral system account hosting the Wayland graphical first-boot onboarding session.
    users.groups.minos-setup = { };
    users.users.minos-setup = {
      isSystemUser = true;
      group = "minos-setup";
      home = "/run/minos-setup/home";
      createHome = true;
      extraGroups = [
        "video"
        "audio"
        "input"
        "networkmanager"
        "lp"
      ];
    };

    systemd.tmpfiles.rules = [
      "d /run/minos-setup 0750 root minos-setup -"
      "d /run/minos-setup/home 0700 minos-setup minos-setup -"
    ];

    # The greeter keeps the last user and session in its home, which the tmpfs root would lose.
    # nofail: without the mount the greeter just starts with an empty home.
    systemd.services.minos-greeter-state = {
      description = "Prepare the persistent cosmic-greeter state directory";
      unitConfig = {
        DefaultDependencies = false;
        RequiresMountsFor = "/mnt/state";
      };
      serviceConfig = sandbox.early // {
        Type = "oneshot";
        RemainAfterExit = true;
        ReadWritePaths = "/mnt/state";
        CapabilityBoundingSet = "CAP_CHOWN CAP_DAC_OVERRIDE CAP_FOWNER";
      };
      # System UIDs are reassigned on each boot of a tmpfs root and may move between releases.
      script = ''
        install -d -m 0750 /mnt/state/cosmic-greeter
        install -d -m 0750 /mnt/state/cosmic-greeter/.config/cosmic/com.system76.CosmicTheme.Mode/v1
        if [ ! -e /mnt/state/cosmic-greeter/.config/cosmic/com.system76.CosmicTheme.Mode/v1/is_dark ]; then
          printf 'true' > /mnt/state/cosmic-greeter/.config/cosmic/com.system76.CosmicTheme.Mode/v1/is_dark
        fi
        chown -R cosmic-greeter:cosmic-greeter /mnt/state/cosmic-greeter
      '';
    };
    fileSystems."/var/lib/cosmic-greeter" = {
      device = "/mnt/state/cosmic-greeter";
      fsType = "none";
      options = [
        "bind"
        "nofail"
        "x-systemd.before=local-fs.target"
        "x-systemd.requires=minos-greeter-state.service"
      ];
    };

    # Keep the journal on the encrypted state volume: a problem is often reported only after a
    # restart, and the root is a tmpfs. nofail: without the mount the journal stays in memory.
    # systemd-tmpfiles sets the directory's group and ACLs, which let wheel read it.
    systemd.services.minos-journal-state = {
      description = "Prepare the persistent journal directory";
      unitConfig = {
        DefaultDependencies = false;
        RequiresMountsFor = "/mnt/state";
      };
      serviceConfig = sandbox.early // {
        Type = "oneshot";
        RemainAfterExit = true;
        ReadWritePaths = "/mnt/state";
      };
      script = "[ -d /mnt/state/journal ] || install -d -m 0755 /mnt/state/journal";
    };
    fileSystems."/var/log/journal" = {
      device = "/mnt/state/journal";
      fsType = "none";
      options = [
        "bind"
        "nofail"
        "x-systemd.before=local-fs.target"
        "x-systemd.requires=minos-journal-state.service"
      ];
    };
    services.journald.settings.Journal = {
      SystemMaxUse = lib.mkDefault "256M";
      MaxRetentionSec = lib.mkDefault "1month";
    };

    # One-time privileged systemd-homed user provisioning daemon gated on `!setup-complete`.
    systemd.services.minos-setupd = {
      description = "MinOS First-Boot Graphical Account Provisioning Socket Daemon";
      wantedBy = [ "multi-user.target" ];
      before = [
        "greetd.service"
        "display-manager.service"
      ];
      after = [
        "systemd-homed.service"
        "mnt-state.mount"
        "systemd-tmpfiles-setup.service"
      ];
      requires = [
        "systemd-homed.service"
        "mnt-state.mount"
      ];
      unitConfig.ConditionPathExists = "!/mnt/state/persist/current/var/lib/minos/setup-complete";
      path = [
        pkgs.systemd
        pkgs.coreutils
        pkgs.openssl
      ];
      serviceConfig = sandbox.strict // {
        # homectl may cache the password in the kernel keyring.
        SystemCallFilter = "@system-service @keyring";
        # Creates the account over D-Bus and hands the first-boot UXP identity to its owner.
        CapabilityBoundingSet = "CAP_CHOWN CAP_DAC_OVERRIDE CAP_DAC_READ_SEARCH CAP_FOWNER CAP_FSETID";
        ReadWritePaths = [
          "/mnt/state"
          "/run/minos-setup"
          "-/run/minos"
          "-/uxp"
        ];
        Type = "simple";
        Group = "minos-setup";
        ExecStart = "${bootBin} firstboot-setupd --socket /run/minos-setup/setup.sock --state /mnt/state";
      };
    };

    hardware.bluetooth.powerOnBoot = lib.mkDefault true;
    # Keep 100% of BLE Audio (LC3 / BAP / Auracast / BLE hearing aids) enabled while suppressing
    # unsolicited internal GATT profile probes and ATT auto-encryption on unbonded UXP Quick-Start
    # (`a3e9827e-0991-4764-acbe-9d85060a369b`) peers and unbonded incoming LE connections.
    hardware.bluetooth.package = lib.mkDefault (
      pkgs.bluez.overrideAttrs (old: {
        patches = (old.patches or [ ]) ++ [
          ../patches/bluez-uxp-unbonded-gatt.patch
        ];
      })
    );
    # Expose org.bluez.Bearer.LE1 / PreferredBearer="le" and enable kernel ISO sockets
    # (`6fbaf188-...`, required for PipeWire LC3 / BAP / Auracast), simultaneous LE
    # Central + Peripheral (`671b10b5-...`), LL Privacy (`15c0a148-...`), and Codec Offload.
    hardware.bluetooth.settings.General = {
      Experimental = lib.mkDefault true;
      KernelExperimental = lib.mkDefault "6fbaf188-05e0-496a-9885-d6ddfdb4e03e,671b10b5-42c0-4696-9227-eb28d1b049d6,15c0a148-c273-11ea-b3de-0242ac130004,a6695ace-ee7f-4fb9-881a-5fac66c629af";
    };

    # Ensure greetd / cosmic-greeter authenticates through the full `login` PAM stack so
    # `pam_systemd_home.so` always unlocks and mounts LUKS2 `systemd-homed` user profiles.
    security.pam.services.greetd = lib.mkIf config.services.greetd.enable {
      text = lib.mkForce ''
        auth     substack     login
        account  include      login
        password substack     login
        ${config.minos.bootSplash.handoffPamRule}
        session  include      login
      '';
    };

    # On Boot #1 (when no homed user exists yet), greetd runs `[initial_session]` launching
    # `cosmic-comp` + `minos-launcher --first-boot`, then automatically drops to `cosmic-greeter`.
    systemd.services.greetd = lib.mkIf config.services.greetd.enable {
      after = [
        "minos-tpm2-firstboot-seal.service"
        "minos-setupd.service"
        "systemd-homed.service"
      ] ++ lib.optional config.hardware.bluetooth.enable "bluetooth.service";
      serviceConfig = {
        ExecStartPre = [ "+${selectGreetdConfig}" ];
        ExecStart = lib.mkForce "${config.services.greetd.package}/bin/greetd --config /run/minos-greetd.toml";
      };
    };

    minos.cli.commands.disk = {
      summary = "Recovery key and automatic unlocking of the encrypted disk";
      order = 50;
      actions.reseal = {
        summary = "Make the disk unlock by itself again, after a firmware change";
        run = "${resealTpm2Bin}/bin/minos-reseal-tpm2";
        root = true;
      };
    };

    # Recovery, tablet OSK, TPM2 reseal tooling, & hardware listing (lsusb, lspci).
    environment.systemPackages =
      [
        resealTpm2Bin
        minosFirstbootGui
        pkgs.wvkbd
        pkgs.usbutils
        pkgs.pciutils
      ]
      ++ lib.optional (cfg.bootPackage != null) cfg.bootPackage
      ++ lib.optionals cfg.enableRescueUki [
        pkgs.xfsprogs
        pkgs.cryptsetup
      ];

    boot.initrd.systemd.initrdBin =
      [
        pkgs.util-linux
        pkgs.coreutils
        pkgs.cryptsetup
      ]
      ++ lib.optional (cfg.bootPackage != null) cfg.bootPackage
      ++ lib.optionals cfg.enableRescueUki [
        pkgs.xfsprogs
        pkgs.cryptsetup
      ];
  };
}
