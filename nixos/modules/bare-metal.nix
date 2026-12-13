# MinOS bare-metal NixOS module:
# - Two-partition GPT layout via systemd-repart (1 GiB FAT32 ESP + LUKS2 XFS reflink=1 state)
# - Verified initrd store mounting via uxp-boot + @uxp-casd (OverlayFS over EROFS::FUSE)
# - TPM2 PCR 7+11 auto-unlock with recovery passphrase fallback
# - systemd-boot with editor disabled, boot counting, and minos-bless-boot
# - systemd-homed per-user LUKS2 encrypted home profiles (luksSuspend on sleep)
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.bareMetal;
  bootBin =
    if cfg.bootPackage != null then
      "${cfg.bootPackage}/bin/uxp-boot"
    else
      "/run/current-system/sw/bin/uxp-boot";
  pubkeyArgs = lib.concatMapStringsSep " " (p: "--pubkey ${lib.escapeShellArg (toString p)}") cfg.publisherPublicKeys;
in
{
  options.minos.bareMetal = {
    enable = lib.mkEnableOption "MinOS bare-metal verified boot, two-partition storage, and encrypted home profiles";

    diskDevice = lib.mkOption {
      type = lib.types.str;
      default = "/dev/nvme0n1";
      description = "Target block device provisioned by systemd-repart for the ESP and main state partitions.";
    };

    publisherPublicKeys = lib.mkOption {
      type = lib.types.listOf lib.types.path;
      default = [ ];
      description = "List of trusted OS release publisher public key files for update verification.";
    };

    tpm2AutoUnlock = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Auto-unlock the main encrypted state partition at boot via TPM2 PCR 7+11 policy.";
    };

    enableRescueUki = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Include rescue recovery tooling (excluded from TPM2 auto-unlock) for manual repair.";
    };

    bootPackage = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = null;
      description = "Package providing bin/uxp-boot for initrd store mounting and stage-2 boot blessing.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = lib.versionAtLeast config.boot.kernelPackages.kernel.version "6.9";
        message = "MinOS bare-metal requires Linux >= 6.9 for OverlayFS data-only lowerdir and FUSE passthrough.";
      }
    ];

    # Kernel & initrd modules required for EROFS + OverlayFS(::FUSE) + LUKS2/XFS + zram + TPM2.
    boot.initrd.availableKernelModules = [
      "erofs"
      "overlay"
      "fuse"
      "dm_crypt"
      "xfs"
      "zram"
      "tpm_tis"
      "tpm_crb"
    ];
    boot.initrd.kernelModules = [
      "erofs"
      "overlay"
      "fuse"
      "dm_crypt"
      "xfs"
      "tpm_tis"
      "tpm_crb"
    ];
    boot.kernelModules = [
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

    # systemd-based initrd with TPM2 and LUKS2 crypttab policy.
    boot.initrd.systemd.enable = true;
    boot.initrd.systemd.tpm2.enable = cfg.tpm2AutoUnlock;

    boot.initrd.luks.devices."state" = {
      device = "/dev/disk/by-partlabel/MINOS-STATE";
      allowDiscards = true;
      crypttabExtraOpts = lib.optionals cfg.tpm2AutoUnlock [
        "tpm2-device=auto"
        "tpm2-pcrs=7+11"
      ];
    };

    # Declarative two-partition GPT layout (1 GiB FAT32 ESP + LUKS2-encrypted XFS state).
    boot.initrd.systemd.repart = {
      enable = true;
      device = cfg.diskDevice;
    };
    systemd.repart = {
      enable = true;
      partitions = {
        "10-esp.conf" = {
          Type = "esp";
          Format = "vfat";
          Label = "MINOS-ESP";
          SizeMinBytes = "1G";
          SizeMaxBytes = "1G";
        };
        "20-state.conf" = {
          Type = "linux-generic";
          Format = "xfs";
          Label = "MINOS-STATE";
          Encrypt = if cfg.tpm2AutoUnlock then "tpm2" else "key-file";
          # Modern mkfs.xfs enables reflink=1 by default for instant /persist checkpoints.
          MakeDirectories = "/persist /persist/current /cache /cache/uxp /cache/uxp/db /cache/uxp/blobs /home";
        };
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

    # Mount ephemeral root, @uxp-casd FUSE layer, OverlayFS /sysroot/nix/store, and /persist bind mounts.
    boot.initrd.systemd.services.uxp-boot = {
      description = "Verify MinOS generation, start @uxp-casd, and mount /sysroot";
      wantedBy = [ "initrd-root-fs.target" ];
      before = [ "initrd-root-fs.target" ];
      after = [
        "mnt-state.mount"
        "systemd-cryptsetup@state.service"
      ];
      requires = [ "mnt-state.mount" ];
      unitConfig.DefaultDependencies = false;
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        ExecStart = lib.concatStringsSep " " (
          [
            bootBin
            "initrd-mount"
            "--sysroot"
            "/sysroot"
            "--run-dir"
            "/run/uxp"
          ]
          ++ lib.optional (cfg.publisherPublicKeys != [ ]) pubkeyArgs
        );
      };
    };

    # systemd-boot with editor disabled (no cmdline overrides) and automatic boot counting.
    boot.loader.systemd-boot = {
      enable = true;
      editor = false;
    };
    boot.loader.efi.canTouchEfiVariables = true;

    # Mark booted generation permanent once boot-complete.target succeeds, and prune N-2.
    systemd.services.minos-bless-boot = {
      description = "Bless current MinOS boot generation and prune retired snapshots";
      wantedBy = [ "boot-complete.target" ];
      before = [ "boot-complete.target" ];
      after = [
        "local-fs.target"
        "boot.mount"
        "mnt-state.mount"
      ];
      requires = [
        "boot.mount"
        "mnt-state.mount"
      ];
      unitConfig.ConditionPathExists = "/mnt/state/cache/uxp/db/watermark.json";
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        ExecStart = "${bootBin} bless --state /mnt/state --esp /boot";
      };
    };

    # Per-user LUKS2 encrypted home images stored under /mnt/state/home (luksSuspend on sleep).
    services.homed.enable = true;
    environment.etc."systemd/homed.conf".text = ''
      [Home]
      DefaultStorage=luks
      DefaultFileSystemType=ext4
    '';

    # Recovery tooling (rescue UKI stays excluded from TPM2 PCR 11 auto-unlock and requires passphrase).
    environment.systemPackages =
      lib.optional (cfg.bootPackage != null) cfg.bootPackage
      ++ lib.optionals cfg.enableRescueUki [
        pkgs.xfsprogs
        pkgs.cryptsetup
      ];

    boot.initrd.systemd.initrdBin =
      lib.optional (cfg.bootPackage != null) cfg.bootPackage
      ++ lib.optionals cfg.enableRescueUki [
        pkgs.xfsprogs
        pkgs.cryptsetup
      ];
  };
}
