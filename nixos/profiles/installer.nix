# Bootable MinOS Zero-Setup USB Appliance Installer (openSUSE Aeon `tik` style):
# - Auto-launches `minos-tik` on tty1 at USB boot — zero CLI flags, zero partitioning forms, zero
#   user/timezone setup on the installer stick, and zero external update URLs.
# - Auto-detects the internal non-USB target disk (or shows a 1-key picker if >1 internal disk),
#   asks for a single confirmation to deploy, and adapts automatically to hardware security:
#     * Default Mode (TPM 2.0 present): generates a 256-bit 8x8-char LUKS2 Recovery Key (stored in
#       `hardware-vault.json` for automatic UXP Fabric escrow on first boot) + stages seamless
#       first-boot TPM 2.0 PCR 7 sealing across the USB -> NVMe Secure Boot transition.
#     * Fallback Mode (No TPM 2.0): prompts solely for a disk encryption passphrase.
# - Generates unique on-device UEFI Secure Boot `PK`/`KEK`/`db` keys inside `/mnt/state`, locally
#   PE-signs `systemd-boot`, `minos-gen1.efi`, and `minos-rescue.efi` with the device's `db.key`
#   after verifying the OS Release Publisher's `ML-DSA-65` signature, and auto-enrolls into UEFI
#   NVRAM when BIOS is in Setup Mode.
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
  bundledRepo = if customRepo != null then customRepo else releaseArtifacts.bootstrapRepo;
  efiArch = releaseArtifacts.efiArch;
  efiBootUpper = lib.toUpper efiArch;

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
    set -euo pipefail
    export PATH="${installerPath}:$PATH"

    REPO_DIR="/etc/minos-installer/repo"
    ASSUME_YES=0
    PASSPHRASE_FILE=""
    FORCE_PASSPHRASE=0
    ENROLL_TPM2=1
    ENROLL_SB=1
    AUTO_REBOOT=0
    DISK=""

    usage() {
      cat <<'EOF'
    minos-install — Aeon-style zero-setup MinOS physical appliance installer

    USAGE:
      minos-install [OPTIONS] [TARGET_DISK]

     When invoked with no TARGET_DISK (as `minos-tik` does automatically on tty1), auto-detects
    internal non-USB storage, selects TPM2 zero-setup encryption (or passphrase fallback when no
    TPM 2.0 is present), generates hardware-local Secure Boot keys on-device, verifies & locally
    PE-signs Generation 1, and prepares graphical first-boot onboarding.

    OPTIONS:
      --disk <DEV>             Explicit target block device (e.g. /dev/nvme0n1)
      --repo <DIR>             Bundled signed release repository (default: /etc/minos-installer/repo)
      --passphrase-file <FILE> Use explicit LUKS2 passphrase file (scripted / non-TPM2 fallback)
      --force-passphrase       Prompt for a LUKS2 passphrase even if TPM 2.0 is available
      --no-tpm2                Disable TPM 2.0 sealing and use passphrase mode
      --no-secure-boot         Skip UEFI Setup Mode NVRAM auto-enrollment (still stages keys)
      --reboot                 Prompt to remove USB media and reboot/poweroff at completion
      --yes, -y                Non-interactive mode (wipes target disk without confirmation prompt)
      -h, --help               Show this help message
    EOF
    }

    while [ $# -gt 0 ]; do
      case "$1" in
        --disk) DISK="$2"; shift 2 ;;
        --repo) REPO_DIR="$2"; shift 2 ;;
        --passphrase-file) PASSPHRASE_FILE="$2"; shift 2 ;;
        --force-passphrase) FORCE_PASSPHRASE=1; shift ;;
        --no-tpm2) ENROLL_TPM2=0; FORCE_PASSPHRASE=1; shift ;;
        --no-secure-boot) ENROLL_SB=0; shift ;;
        --reboot) AUTO_REBOOT=1; shift ;;
        --yes|-y) ASSUME_YES=1; shift ;;
        -h|--help) usage; exit 0 ;;
        -*)
          echo "Unknown option: $1" >&2
          usage >&2
          exit 2
          ;;
        *)
          DISK="$1"
          shift
          ;;
      esac
    done

    if [ "$(id -u)" -ne 0 ]; then
      echo "minos-install must run as root." >&2
      exit 1
    fi

    if [ ! -r "$REPO_DIR/publisher.pub" ]; then
      echo "Error: missing OS Release Publisher key $REPO_DIR/publisher.pub." >&2
      exit 1
    fi

    # Identify live boot backing disk so we NEVER offer the installer USB stick as an install target
    LIVE_DISK=""
    for mp in /iso /nix/.ro-store /; do
      src_dev="$(findmnt -n -o SOURCE "$mp" 2>/dev/null | head -n1 || true)"
      if [ -n "$src_dev" ] && [ -b "$src_dev" ]; then
        pk="$(lsblk -ndo PKNAME "$src_dev" 2>/dev/null | head -n1 || true)"
        if [ -n "$pk" ]; then
          LIVE_DISK="/dev/$pk"
          break
        else
          LIVE_DISK="$src_dev"
          break
        fi
      fi
    done

    # Auto-detect internal non-USB disks when no explicit DISK was passed
    if [ -z "$DISK" ]; then
      CANDIDATES=()
      while IFS= read -r line; do
        [ -z "$line" ] && continue
        dev="$(printf '%s' "$line" | awk '{print $1}')"
        tran="$(printf '%s' "$line" | awk '{print $2}')"
        rm_flag="$(printf '%s' "$line" | awk '{print $3}')"
        [ "$dev" = "$LIVE_DISK" ] && continue
        case "$dev" in
          /dev/loop*|/dev/ram*|/dev/zram*|/dev/sr*|/dev/fd*) continue ;;
        esac
        if [ "$tran" = "usb" ] || [ "$rm_flag" = "1" ]; then
          continue
        fi
        CANDIDATES+=("$dev")
      done < <(lsblk -dn -p -o NAME,TRAN,RM,TYPE | awk '$4 == "disk" {print $1, ($2==""?"none":$2), $3}')

      # Fallback if test VM / external thunderbolt enclosure has RM=1 or no standard transport
      if [ "''${#CANDIDATES[@]}" -eq 0 ]; then
        while IFS= read -r dev; do
          [ -z "$dev" ] && continue
          [ "$dev" = "$LIVE_DISK" ] && continue
          case "$dev" in
            /dev/loop*|/dev/ram*|/dev/zram*|/dev/sr*|/dev/fd*) continue ;;
          esac
          CANDIDATES+=("$dev")
        done < <(lsblk -dn -p -o NAME,TYPE | awk '$2 == "disk" {print $1}')
      fi

      if [ "''${#CANDIDATES[@]}" -eq 0 ]; then
        echo "No target internal disk detected." >&2
        lsblk -d -o NAME,SIZE,MODEL,TRAN,RM,TYPE >&2 || true
        exit 1
      elif [ "''${#CANDIDATES[@]}" -eq 1 ]; then
        DISK="''${CANDIDATES[0]}"
      else
        if [ "$ASSUME_YES" -eq 1 ]; then
          echo "Multiple internal disks detected (''${CANDIDATES[*]}); pass --disk <DEV> with --yes." >&2
          exit 2
        fi
        echo ""
        echo "Multiple internal disks detected — select target disk for MinOS:"
        idx=1
        for c in "''${CANDIDATES[@]}"; do
          desc="$(lsblk -dn -o SIZE,MODEL "$c" | tr -s ' ')"
          printf "  [%d] %s (%s)\n" "$idx" "$c" "$desc"
          idx=$((idx + 1))
        done
        echo "  [s] Drop to rescue shell"
        while true; do
          printf "\nSelect disk [1-%d or s]: " "''${#CANDIDATES[@]}"
          read -r choice
          if [ "$choice" = "s" ] || [ "$choice" = "S" ]; then
            echo "Dropping to root shell."
            exit 0
          fi
          if printf '%s' "$choice" | grep -Eq '^[0-9]+$' && [ "$choice" -ge 1 ] && [ "$choice" -le "''${#CANDIDATES[@]}" ]; then
            DISK="''${CANDIDATES[$((choice - 1))]}"
            break
          fi
        done
      fi
    fi

    if [ ! -b "$DISK" ]; then
      echo "Error: $DISK is not a block device." >&2
      exit 1
    fi

    HAS_TPM2=0
    if [ "$ENROLL_TPM2" -eq 1 ] && [ "$FORCE_PASSPHRASE" -eq 0 ] && [ -z "$PASSPHRASE_FILE" ] && { [ -e /dev/tpmrm0 ] || [ -e /dev/tpm0 ]; }; then
      HAS_TPM2=1
    fi

    SETUP_MODE=0
    if [ -d /sys/firmware/efi/efivars ]; then
      SETUP_FILE="$(ls /sys/firmware/efi/efivars/SetupMode-* 2>/dev/null | head -n1 || true)"
      if [ -n "$SETUP_FILE" ] && [ "$(od -An -t u1 -j 4 -N 1 "$SETUP_FILE" 2>/dev/null | tr -d ' ')" = "1" ]; then
        SETUP_MODE=1
      fi
    fi

    DISK_DESC="$(lsblk -dn -o SIZE,MODEL "$DISK" 2>/dev/null | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' || echo "$DISK")"

    echo ""
    echo "======================================================================"
    echo "  MinOS Appliance Installer (Zero-Setup)"
    echo "======================================================================"
    echo "  Target Disk   : $DISK ($DISK_DESC)"
    if [ "$HAS_TPM2" -eq 1 ]; then
      echo "  Disk Security : TPM 2.0 Auto-Seal + 256-bit UXP Vault Recovery Key"
    else
      echo "  Disk Security : LUKS2 Passphrase Mode (no TPM 2.0 detected)"
    fi
    if [ "$SETUP_MODE" -eq 1 ] && [ "$ENROLL_SB" -eq 1 ]; then
      echo "  Secure Boot   : On-Device Keygen + Automatic UEFI Setup Mode Enroll"
    else
      echo "  Secure Boot   : On-Device Keygen + Staged (/boot/loader/keys/auto)"
    fi
    BUNDLED_GEN="$(jq -r '.latest_generation // 1' "$REPO_DIR/channels/${system}/stable.json" 2>/dev/null || echo 1)"
    echo "  OS Release    : Generation $BUNDLED_GEN (OS Publisher ML-DSA-65 verified)"
    echo "======================================================================"
    echo ""

    if [ "$ASSUME_YES" -ne 1 ]; then
      printf "Deploy MinOS to %s? ALL EXISTING DATA ON THIS DISK WILL BE ERASED [y/N]: " "$DISK"
      read -r confirm
      case "$confirm" in
        y|Y|yes|YES) ;;
        *)
          echo "Installation cancelled. You can re-run 'minos-tik' or inspect from this shell."
          exit 0
          ;;
      esac
    fi

    TMP_PASS="$(mktemp /run/minos-luks-XXXXXX)"
    TMP_FIRSTBOOT="$(mktemp /run/minos-fb-XXXXXX)"
    chmod 0600 "$TMP_PASS" "$TMP_FIRSTBOOT"
    cleanup() {
      rm -f "$TMP_PASS" "$TMP_FIRSTBOOT"
      umount /mnt/minos-install/esp 2>/dev/null || true
      umount /mnt/minos-install/state 2>/dev/null || true
      cryptsetup close minos-install-state 2>/dev/null || true
    }
    trap cleanup EXIT

    RECOVERY_KEY_GENERATED=""
    if [ -n "$PASSPHRASE_FILE" ]; then
      tr -d '\r\n' < "$PASSPHRASE_FILE" > "$TMP_PASS"
    elif [ "$HAS_TPM2" -eq 1 ]; then
      RECOVERY_KEY_GENERATED="$(uxp-boot gen-recovery-key --out "$TMP_PASS")"
    else
      while true; do
        printf "\nEnter disk encryption passphrase: "
        stty -echo
        IFS= read -r p1
        stty echo
        printf "\nConfirm disk encryption passphrase: "
        stty -echo
        IFS= read -r p2
        stty echo
        printf "\n"
        if [ -n "$p1" ] && [ "$p1" = "$p2" ]; then
          printf '%s' "$p1" > "$TMP_PASS"
          unset p1 p2
          break
        fi
        echo "Passphrases did not match or were empty; please try again."
      done
    fi

    # 1. Partition target disk: p1 = 1 GiB FAT32 ESP (MINOS-ESP), p2 = remaining LUKS2/XFS (MINOS-STATE)
    echo "[1/5] Partitioning $DISK (1 GiB ESP + LUKS2/XFS state)..."
    wipefs -af "$DISK" >/dev/null
    sgdisk --zap-all "$DISK" >/dev/null
    parted -s "$DISK" \
      mklabel gpt \
      mkpart MINOS-ESP fat32 1MiB 1025MiB \
      set 1 esp on \
      mkpart MINOS-STATE 1025MiB 100%
    udevadm settle --timeout=10 || sleep 1

    case "$DISK" in
      *nvme*|*mmcblk*|*loop*)
        ESP_PART="''${DISK}p1"
        STATE_PART="''${DISK}p2"
        ;;
      *)
        ESP_PART="''${DISK}1"
        STATE_PART="''${DISK}2"
        ;;
    esac

    for _ in 1 2 3 4 5; do
      [ -b "$ESP_PART" ] && [ -b "$STATE_PART" ] && break
      partprobe "$DISK" 2>/dev/null || true
      sleep 1
    done

    mkfs.vfat -F 32 -n MINOS-ESP "$ESP_PART" >/dev/null

    # 2. Format LUKS2 container + XFS (reflink=1)
    echo "[2/5] Formatting LUKS2 container + XFS (reflink=1) on $STATE_PART..."
    cryptsetup luksFormat \
      --type luks2 \
      --batch-mode \
      --label MINOS-STATE \
      --pbkdf argon2id \
      --key-file "$TMP_PASS" \
      "$STATE_PART"

    if [ "$HAS_TPM2" -eq 1 ]; then
      # Stage a one-boot transition keyfile so Boot #1 unlocks seamlessly after UEFI Secure Boot
      # activates the new device PK/KEK/db (changing PCR 7), then Boot #1 seals TPM 2.0 PCR 7 to
      # the live NVMe Secure Boot state and shreds this transition keyslot before greetd starts.
      head -c 64 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$TMP_FIRSTBOOT"
      cryptsetup luksAddKey --batch-mode --key-file "$TMP_PASS" "$STATE_PART" "$TMP_FIRSTBOOT"
    fi

    cryptsetup open --key-file "$TMP_PASS" "$STATE_PART" minos-install-state
    mkfs.xfs -f -m reflink=1 -L MINOS-STATE /dev/mapper/minos-install-state >/dev/null

    mkdir -p /mnt/minos-install/state /mnt/minos-install/esp
    mount -t xfs -o noatime /dev/mapper/minos-install-state /mnt/minos-install/state
    mount -t vfat -o umask=0077 "$ESP_PART" /mnt/minos-install/esp

    # 3. Generate on-device UEFI Secure Boot PK/KEK/db keys inside encrypted /mnt/state
    echo "[3/5] Generating unique on-device UEFI Secure Boot keys..."
    mkdir -p /mnt/minos-install/esp/EFI/BOOT /mnt/minos-install/esp/EFI/systemd /mnt/minos-install/esp/EFI/Linux /mnt/minos-install/esp/loader
    if [ -r "$REPO_DIR/ukis/systemd-boot${efiArch}.efi" ]; then
      BOOT_EFI="$REPO_DIR/ukis/systemd-boot${efiArch}.efi"
    else
      BOOT_EFI="${releaseArtifacts.systemdBootEfi}"
    fi
    cp "$BOOT_EFI" "/mnt/minos-install/esp/EFI/BOOT/BOOT${efiBootUpper}.EFI"
    cp "$BOOT_EFI" "/mnt/minos-install/esp/EFI/systemd/systemd-boot${efiArch}.efi"
    if [ -d /sys/firmware/efi/efivars ]; then
      bootctl --esp-path=/mnt/minos-install/esp --no-variables install 2>/dev/null || true
      cp "$BOOT_EFI" "/mnt/minos-install/esp/EFI/BOOT/BOOT${efiBootUpper}.EFI"
      cp "$BOOT_EFI" "/mnt/minos-install/esp/EFI/systemd/systemd-boot${efiArch}.efi"
      efibootmgr --create --disk "$DISK" --part 1 --label "MinOS" --loader "\\EFI\\systemd\\systemd-boot${efiArch}.efi" >/dev/null 2>&1 || true
    fi

    SB_ARGS=(--state /mnt/minos-install/state --esp /mnt/minos-install/esp --hostname minos)
    if [ "$HAS_TPM2" -eq 1 ]; then
      SB_ARGS+=(--tpm2-sealed --recovery-key-file "$TMP_PASS")
    fi
    uxp-boot init-device-sb "''${SB_ARGS[@]}"

    # 4. Verify OS Release Publisher ML-DSA-65 signature & seed bundled generation (locally PE-signing UKIs with device db.key)
    echo "[4/5] Verifying OS Publisher ML-DSA-65 release & locally signing Generation $BUNDLED_GEN UKIs..."
    uxp-boot seed-install \
      --repo "$REPO_DIR" \
      --state /mnt/minos-install/state \
      --esp /mnt/minos-install/esp \
      --pubkey "$REPO_DIR/publisher.pub"

    if [ "$HAS_TPM2" -eq 1 ]; then
      install -m 0600 "$TMP_FIRSTBOOT" /mnt/minos-install/esp/EFI/Linux/.firstboot-tpm2.key
    fi

    # 5. Stage public Secure Boot keys onto ESP & auto-enroll into UEFI NVRAM if BIOS is in Setup Mode
    echo "[5/5] Finalizing Secure Boot enrollment & graphical first-boot onboarding..."
    if [ "$ENROLL_SB" -eq 1 ]; then
      uxp-boot init-device-sb "''${SB_ARGS[@]}" --enroll-nvram
    fi

    sync
    echo ""
    echo "======================================================================"
    echo "  MinOS Generation $BUNDLED_GEN deployed to $DISK!"
    echo "======================================================================"
    if [ -n "$RECOVERY_KEY_GENERATED" ]; then
      echo ""
      echo "  LUKS2 Recovery Key (automatically escrowed to your UXP Fabric when"
      echo "  you pair on first boot — snap a photo as an offline backup):"
      echo ""
      echo "    $RECOVERY_KEY_GENERATED"
      echo ""
    fi
    echo "  On first boot, MinOS will open COSMIC onboarding to create your"
    echo "  encrypted home account, pair with your UXP Fabric, and escrow your"
    echo "  hardware vault keys."
    echo "======================================================================"

    if [ "$AUTO_REBOOT" -eq 1 ] && [ "$ASSUME_YES" -ne 1 ]; then
      printf "\nUnplug the USB installer stick and press Enter to reboot (or type 's' for shell): "
      read -r post_action
      if [ "$post_action" != "s" ] && [ "$post_action" != "S" ]; then
        systemctl reboot
      fi
    fi
  '';

  minosTikBin = pkgs.writeShellScriptBin "minos-tik" ''
    exec ${minosInstallBin}/bin/minos-install --reboot "$@"
  '';
in
{
  imports = [
    (modulesPath + "/installer/cd-dvd/installation-cd-minimal.nix")
  ];

  networking.hostName = "minos-installer";
  networking.networkmanager.enable = true;
  networking.wireless.enable = lib.mkForce false;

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
