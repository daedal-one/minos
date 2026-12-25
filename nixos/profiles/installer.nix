# Bootable MinOS Zero-Setup USB Appliance Installer (openSUSE Aeon `tik` style):
# - Auto-launches `minos-tik` on tty1 at USB boot — zero CLI flags, zero partitioning forms, zero
#   user/timezone setup on the installer stick, and zero external update URLs.
# - Auto-detects the internal non-USB target disk (or shows a 1-key picker if >1 internal disk),
#   asks for a single confirmation to deploy, and encrypts the disk:
#     * It generates a 256-bit 8x8-char LUKS2 Recovery Key (stored in `hardware-vault.json` for
#       automatic UXP Fabric escrow on first boot) + stages a one-boot key. First boot seals
#       TPM 2.0 PCR 7, wipes the one-boot key, and only then lets the owner set up the machine.
# - MinOS needs a TPM 2.0 and Secure Boot. Without them it stops before touching the disk.
# - Generates unique on-device UEFI Secure Boot `PK`/`KEK`/`db` keys inside `/mnt/state`, locally
#   PE-signs `systemd-boot`, `minos-gen1.efi`, and `minos-rescue.efi` with the device's `db.key`
#   after verifying the OS Release Publisher's `ML-DSA-65` signature, and auto-enrolls into UEFI
#   NVRAM. The firmware has to be in Setup Mode.
{
  self,
  releaseArtifacts,
  customRepo ? null,
}:
{
  config,
  lib,
  pkgs,
  modulesPath,
  ...
}:
let
  system = pkgs.stdenv.hostPlatform.system;
  uxpBoot = self.packages.${system}.uxp-boot;
  minosInstaller = self.packages.${system}.minos-installer;
  bundledRepo = if customRepo != null then customRepo else releaseArtifacts.bootstrapRepo;
  efiArch = releaseArtifacts.efiArch;
  daedalBootTheme = import ../lib/daedal-grub-theme.nix {
    inherit pkgs;
    logoSvg = ../../docs/minos-logo.svg;
  };

  installerPath = lib.makeBinPath [
    uxpBoot
    pkgs.coreutils
    pkgs.util-linux
    pkgs.parted
    pkgs.gptfdisk
    pkgs.dosfstools
    pkgs.xfsprogs
    pkgs.cryptsetup
    pkgs.systemd
    pkgs.efibootmgr
    pkgs.efitools
    pkgs.sbsigntool
    pkgs.jq
    pkgs.gnugrep
    pkgs.gnused
    pkgs.gawk
    pkgs.openssl
    pkgs.procps
  ];

  minosInstallBin = pkgs.writeShellScriptBin "minos-install" ''
    export PATH="${installerPath}:$PATH"
    export MINOS_EFI_ARCH="${efiArch}"
    export MINOS_SYSTEM="${system}"
    export MINOS_SYSTEMD_BOOT_EFI="${releaseArtifacts.systemdBootEfi}"
    exec ${minosInstaller}/bin/minos-installer "$@"
  '';

  minosTikBin = pkgs.writeShellScriptBin "minos-tik" ''
    exec ${minosInstallBin}/bin/minos-install --reboot "$@"
  '';
in
{
  imports = [
    (modulesPath + "/installer/cd-dvd/installation-cd-minimal.nix")
  ];

  # The update VM test (nixos/tests/minos-update.nix) runs this same installer.
  system.build.minosInstall = minosInstallBin;

  networking.hostName = "minos-installer";
  networking.networkmanager.enable = true;
  networking.wireless.enable = lib.mkForce false;

  # Brand the USB stick bootloader & ISO metadata with MinOS / Daedal theming
  system.nixos.distroName = lib.mkForce "MinOS";
  system.nixos.distroId = lib.mkForce "minos";
  isoImage.isoBaseName = lib.mkForce "minos-installer";
  isoImage.volumeID = lib.mkForce "MINOS_INSTALLER";
  isoImage.appendToMenuLabel = lib.mkForce " (Zero-Setup Appliance Installer)";
  isoImage.grubTheme = lib.mkForce daedalBootTheme.grubTheme;
  isoImage.efiSplashImage = lib.mkForce daedalBootTheme.efiSplashImage;
  isoImage.splashImage = lib.mkForce daedalBootTheme.biosSplashImage;

  # Daedal dark palette on the Linux framebuffer console (tty1)
  console.colors = [
    "0B0E14" # 0  black (Daedal Void)
    "F87171" # 1  red (Rose)
    "34D399" # 2  green (Emerald)
    "FBBF24" # 3  yellow (Amber)
    "5E71EC" # 4  blue (MinOS Indigo)
    "A78BFA" # 5  magenta (Violet)
    "3AB1F3" # 6  cyan (MinOS Cyan)
    "E2E8F0" # 7  white (Slate-200)
    "64748B" # 8  bright black (Muted)
    "FB7185" # 9  bright red
    "6EE7B7" # 10 bright green
    "FDE68A" # 11 bright yellow
    "818CF8" # 12 bright blue
    "C4B5FD" # 13 bright magenta
    "38BDF8" # 14 bright cyan (Daedal Sky)
    "F8FAFC" # 15 bright white (Primary Text)
  ];

  boot.kernelPackages = pkgs.linuxPackages_latest;
  boot.supportedFilesystems = lib.mkForce [
    "vfat"
    "xfs"
    "ext4"
    "erofs"
  ];

  hardware.enableRedistributableFirmware = true;

  environment.etc."minos-installer/repo".source = bundledRepo;

  # Aeon-style zero-setup appliance boot: auto-login on tty1 and launch `minos-tik` immediately
  # unless `minos.manual=1` was passed on the kernel command line.
  services.getty.autologinUser = lib.mkForce "root";
  programs.bash.loginShellInit = ''
    if [ "$(tty 2>/dev/null || true)" = "/dev/tty1" ] && [ ! -f /run/minos-tik-ran ]; then
      touch /run/minos-tik-ran
      if ! grep -qw "minos.manual=1" /proc/cmdline 2>/dev/null; then
        minos-tik || true
      fi
    fi
  '';

  services.getty.helpLine = ''

    ===================================================================
     MinOS Zero-Setup USB Appliance Installer
     - Re-run zero-setup installer :  minos-tik
     - Connect to Wi-Fi (optional) :  nmtui
    ===================================================================
  '';

  environment.systemPackages = with pkgs; [
    minosInstallBin
    minosTikBin
    uxpBoot
    cryptsetup
    xfsprogs
    parted
    gptfdisk
    dosfstools
    efibootmgr
    efitools
    sbsigntool
    sbctl
    jq
    vim
  ];

  isoImage.squashfsCompression = "zstd -Xcompression-level 6";
  system.stateVersion = "26.05";
}
