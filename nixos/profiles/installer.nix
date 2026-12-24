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
  bundledRepo = if customRepo != null then customRepo else releaseArtifacts.bootstrapRepo;
  efiArch = releaseArtifacts.efiArch;
  efiBootUpper = lib.toUpper efiArch;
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
    set -euo pipefail
    export PATH="${installerPath}:$PATH"

    REPO_DIR="/etc/minos-installer/repo"
    ASSUME_YES=0
    AUTO_REBOOT=0
    DISK=""

    usage() {
      cat <<'EOF'
    minos-install — Aeon-style zero-setup MinOS physical appliance installer

    USAGE:
      minos-install [OPTIONS] [TARGET_DISK]

     When invoked with no TARGET_DISK (as `minos-tik` does automatically on tty1), auto-detects
    internal non-USB storage, sets up TPM2 zero-setup encryption, generates hardware-local Secure Boot keys on-device, verifies & locally
    PE-signs Generation 1, and prepares graphical first-boot onboarding.

    OPTIONS:
      --disk <DEV>             Explicit target block device (e.g. /dev/nvme0n1)
      --repo <DIR>             Bundled signed release repository (default: /etc/minos-installer/repo)
      --reboot                 Prompt to remove USB media and reboot/poweroff at completion
      --yes, -y                Non-interactive mode (wipes target disk without confirmation prompt)
      -h, --help               Show this help message

    MinOS needs a TPM 2.0, and firmware in Secure Boot Setup Mode. There is no way around either.
    EOF
    }

    while [ $# -gt 0 ]; do
      case "$1" in
        --disk) DISK="$2"; shift 2 ;;
        --repo) REPO_DIR="$2"; shift 2 ;;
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

    # Before anything else: without these two, nothing can vouch for the system that starts.
    uxp-boot check-platform --setup-mode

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


    DISK_DESC="$(lsblk -dn -o SIZE,MODEL "$DISK" 2>/dev/null | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' || echo "$DISK")"

    # Daedal / MinOS console styling (maps cleanly onto the Daedal console.colors palette)
    if [ -t 1 ]; then
      C_RESET=$'\033[0m'
      C_BOLD=$'\033[1m'
      C_DIM=$'\033[90m'
      C_CYAN=$'\033[1;36m'
      C_INDIGO=$'\033[1;34m'
      C_GREEN=$'\033[1;32m'
      C_AMBER=$'\033[1;33m'
      C_RED=$'\033[1;31m'
      C_WHITE=$'\033[1;37m'
    else
      C_RESET="" C_BOLD="" C_DIM="" C_CYAN="" C_INDIGO="" C_GREEN="" C_AMBER="" C_RED="" C_WHITE=""
    fi

    step_start() {
      printf "\n%s[%s/5]%s %s%s%s\n" "$C_CYAN" "$1" "$C_RESET" "$C_BOLD" "$2" "$C_RESET"
    }
    step_done() {
      printf "  %s[OK]%s %s\n" "$C_GREEN" "$C_RESET" "$1"
    }

    # Exact-width box helpers (74 inner chars, 76 total — fits 80-col consoles cleanly)
    BOX_H="──────────────────────────────────────────────────────────────────────────"
    box_top() { printf "%s┌%s┐%s\n" "$1" "$BOX_H" "$C_RESET"; }
    box_mid() { printf "%s├%s┤%s\n" "$1" "$BOX_H" "$C_RESET"; }
    box_bot() { printf "%s└%s┘%s\n" "$1" "$BOX_H" "$C_RESET"; }
    box_kv() {
      local bc="$1" label="$2" val="$3"
      printf "%s│%s  %s%-13s%s : %-54.54s  %s│%s\n" "$bc" "$C_RESET" "$C_DIM" "$label" "$C_RESET" "$val" "$bc" "$C_RESET"
    }
    box_plain() {
      local bc="$1" tc="$2" text="$3"
      printf "%s│%s %s%-72.72s%s %s│%s\n" "$bc" "$C_RESET" "$tc" "$text" "$C_RESET" "$bc" "$C_RESET"
    }

    if [ -t 1 ] && [ "$ASSUME_YES" -ne 1 ]; then
      clear || true
    fi

    BUNDLED_GEN="$(jq -r '.latest_generation // 1' "$REPO_DIR/channels/${system}/stable.json" 2>/dev/null || echo 1)"

    echo ""
    box_top "$C_INDIGO"
    printf "%s│%s  %sMinOS%s %s·%s %s%-62.62s%s  %s│%s\n" \
      "$C_INDIGO" "$C_RESET" "$C_CYAN" "$C_RESET" "$C_DIM" "$C_RESET" "$C_WHITE" "Daedal Zero-Setup Appliance Installer" "$C_RESET" "$C_INDIGO" "$C_RESET"
    box_mid "$C_INDIGO"
    box_kv "$C_INDIGO" "Target Disk" "$DISK ($DISK_DESC)"
    box_kv "$C_INDIGO" "Disk Security" "TPM 2.0 + 256-bit Recovery Key"
    box_kv "$C_INDIGO" "Secure Boot" "On-Device Keygen + Auto UEFI Setup Mode Enroll"
    box_kv "$C_INDIGO" "OS Release" "Generation $BUNDLED_GEN (OS Publisher ML-DSA-65 verified)"
    box_bot "$C_INDIGO"
    echo ""

    INSTALL_LOG="/run/minos-install.log"
    : > "$INSTALL_LOG"

    TMP_PASS="$(mktemp /run/minos-luks-XXXXXX)"
    TMP_FIRSTBOOT="$(mktemp /run/minos-fb-XXXXXX)"
    chmod 0600 "$TMP_PASS" "$TMP_FIRSTBOOT"
    STTY_SAVED=""
    restore_tty() {
      if [ -n "$STTY_SAVED" ] && [ -t 0 ]; then
        stty "$STTY_SAVED" 2>/dev/null || true
        STTY_SAVED=""
      fi
    }
    cleanup() {
      rc=$?
      restore_tty
      rm -f "$TMP_PASS" "$TMP_FIRSTBOOT"
      umount /mnt/minos-install/esp 2>/dev/null || true
      umount /mnt/minos-install/state 2>/dev/null || true
      cryptsetup close minos-install-state 2>/dev/null || true
      if [ "$rc" -ne 0 ] && [ -s "$INSTALL_LOG" ]; then
        printf "\n%s[ERR]%s Installer failed (exit %d). Recent log (%s):\n" "$C_RED" "$C_RESET" "$rc" "$INSTALL_LOG" >&2
        tail -n 20 "$INSTALL_LOG" >&2 || true
      fi
    }
    trap cleanup EXIT

    RECOVERY_KEY_GENERATED="$(uxp-boot gen-recovery-key --out "$TMP_PASS")"

    # The recovery key is the only way in if the TPM cannot unlock; make sure it is written down.
    if [ "$ASSUME_YES" -ne 1 ]; then
      echo ""
      echo "Recovery key. Write it down or photograph it now; it is the only way in if the"
      echo "firmware or the Secure Boot keys change:"
      printf "\n    %s%s%s\n\n" "$C_AMBER" "$RECOVERY_KEY_GENERATED" "$C_RESET"
      while true; do
        printf "Type its last 8 characters to confirm you saved it: "
        read -r typed
        [ "$typed" = "''${RECOVERY_KEY_GENERATED##*-}" ] && break
        echo "That does not match."
      done
    fi

    if [ "$ASSUME_YES" -ne 1 ]; then
      printf "%s!%s Deploy MinOS to %s%s%s? %sALL EXISTING DATA ON THIS DISK WILL BE ERASED%s [y/N]: " \
        "$C_AMBER" "$C_RESET" "$C_BOLD" "$DISK" "$C_RESET" "$C_AMBER" "$C_RESET"
      read -r confirm
      case "$confirm" in
        y|Y|yes|YES) ;;
        *)
          echo "Installation cancelled. You can re-run 'minos-tik' or inspect from this shell."
          exit 0
          ;;
      esac
    fi

    # Never interrupt an install mid-flight: once we start touching the target disk,
    # LUKS, and UEFI NVRAM, ignore Ctrl+C / Ctrl+\ / Ctrl+Z / SIGHUP (inherited as
    # SIG_IGN by child processes) and disable tty signal generation until Step 5 completes.
    trap "" INT QUIT TSTP HUP
    if [ -t 0 ]; then
      STTY_SAVED="$(stty -g 2>/dev/null || true)"
      stty -isig -echo 2>/dev/null || true
    fi

    # 1. Partition target disk: p1 = 1 GiB FAT32 ESP (MINOS-ESP), p2 = remaining LUKS2/XFS (MINOS-STATE)
    step_start 1 "Partitioning $DISK (1 GiB ESP + LUKS2/XFS state)..."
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
    step_done "GPT layout created ($ESP_PART + $STATE_PART)"

    # 2. Format LUKS2 container + XFS (reflink=1)
    step_start 2 "Formatting LUKS2 container + XFS (reflink=1) on $STATE_PART..."
    cryptsetup luksFormat \
      --type luks2 \
      --batch-mode \
      --label MINOS-STATE \
      --pbkdf argon2id \
      --key-file "$TMP_PASS" \
      "$STATE_PART"

    # Stage a one-boot transition keyfile so Boot #1 unlocks seamlessly after UEFI Secure Boot
    # activates the new device PK/KEK/db (changing PCR 7), then Boot #1 seals TPM 2.0 PCR 7 to
    # the live NVMe Secure Boot state and shreds this transition keyslot before greetd starts.
    head -c 64 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$TMP_FIRSTBOOT"
    cryptsetup luksAddKey --batch-mode --key-file "$TMP_PASS" "$STATE_PART" "$TMP_FIRSTBOOT"

    cryptsetup open --key-file "$TMP_PASS" "$STATE_PART" minos-install-state
    mkfs.xfs -f -m reflink=1 -L MINOS-STATE /dev/mapper/minos-install-state >/dev/null

    mkdir -p /mnt/minos-install/state /mnt/minos-install/esp
    mount -t xfs -o noatime /dev/mapper/minos-install-state /mnt/minos-install/state
    mount -t vfat -o umask=0077 "$ESP_PART" /mnt/minos-install/esp
    step_done "Encrypted LUKS2 + XFS state mounted"

    # 3. Generate on-device UEFI Secure Boot PK/KEK/db keys inside encrypted /mnt/state
    step_start 3 "Generating unique on-device UEFI Secure Boot keys..."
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

    SB_ARGS=(--state /mnt/minos-install/state --esp /mnt/minos-install/esp --hostname minos --recovery-key-file "$TMP_PASS")
    SB_OUT="$(uxp-boot init-device-sb "''${SB_ARGS[@]}" 2>&1 | tee -a "$INSTALL_LOG")"
    SB_POSTURE="$(printf '%s\n' "$SB_OUT" | sed -n 's/^secure_boot_posture=\([^ ]*\).*/\1/p' | tail -n1 || true)"
    step_done "Device PK/KEK/db generated ''${SB_POSTURE:+($SB_POSTURE)}"

    # 4. Verify OS Release Publisher ML-DSA-65 signature & seed bundled generation (locally PE-signing UKIs with device db.key)
    step_start 4 "Verifying OS Publisher ML-DSA-65 release & hydrating Generation $BUNDLED_GEN..."
    uxp-boot seed-install \
      --repo "$REPO_DIR" \
      --state /mnt/minos-install/state \
      --esp /mnt/minos-install/esp \
      --pubkey "$REPO_DIR/publisher.pub" | tee -a "$INSTALL_LOG" >/dev/null

    install -m 0600 "$TMP_FIRSTBOOT" /mnt/minos-install/esp/EFI/Linux/.firstboot-tpm2.key
    step_done "Generation $BUNDLED_GEN verified, signed & blessed"

    # 5. Stage public Secure Boot keys onto ESP & enroll them into UEFI NVRAM
    step_start 5 "Finalizing Secure Boot enrollment & first-boot onboarding..."
    SB_OUT="$(uxp-boot init-device-sb "''${SB_ARGS[@]}" --enroll-nvram 2>&1 | tee -a "$INSTALL_LOG")"
    SB_POSTURE="$(printf '%s\n' "$SB_OUT" | sed -n 's/^secure_boot_posture=\([^ ]*\).*/\1/p' | tail -n1 || true)"

    # Unmount and close the installed NVMe filesystems *before* prompting so the target disk is
    # 100% flushed and clean even if the user unplugs the USB stick or powers off immediately.
    sync
    umount /mnt/minos-install/esp
    umount /mnt/minos-install/state
    cryptsetup close minos-install-state
    rm -f "$TMP_PASS" "$TMP_FIRSTBOOT"
    sync
    echo 1 > /proc/sys/kernel/sysrq 2>/dev/null || true
    step_done "Secure Boot staged & target disk cleanly unmounted"

    # Install finished safely — re-enable tty signals/echo and drain any stray keystrokes
    # pressed during the non-interruptible phase before prompting to reboot.
    restore_tty
    if [ -t 0 ]; then
      while read -r -t 0.01 -n 10000 _ 2>/dev/null; do :; done
    fi
    trap - INT QUIT TSTP HUP

    echo ""
    box_top "$C_GREEN"
    printf "%s│%s  %s[OK]%s %s%-65.65s%s  %s│%s\n" \
      "$C_GREEN" "$C_RESET" "$C_GREEN" "$C_RESET" "$C_WHITE" "MinOS Generation $BUNDLED_GEN deployed to $DISK!" "$C_RESET" "$C_GREEN" "$C_RESET"
    box_bot "$C_GREEN"
    echo ""
    box_top "$C_CYAN"
    box_plain "$C_CYAN" "$C_BOLD" "LUKS2 Recovery Key (snap a photo as an offline backup)"
    box_plain "$C_CYAN" "$C_AMBER" "$RECOVERY_KEY_GENERATED"
    box_plain "$C_CYAN" "$C_DIM" "Automatically escrowed to your UXP Fabric on first-boot pairing."
    box_bot "$C_CYAN"
    echo ""
    echo "Make sure Secure Boot is turned on in the firmware. MinOS does not start without it."
    echo ""
    printf "  %sOn first boot, MinOS will open COSMIC onboarding to create your%s\n" "$C_DIM" "$C_RESET"
    printf "  %sencrypted home account, pair with your UXP Fabric, and escrow your%s\n" "$C_DIM" "$C_RESET"
    printf "  %shardware vault keys.%s\n" "$C_DIM" "$C_RESET"
    echo ""

    if [ "$AUTO_REBOOT" -eq 1 ] && [ "$ASSUME_YES" -ne 1 ]; then
      printf "%sPress Enter to reboot (remove the USB stick once the screen turns off)%s, or type 's' for shell: " "$C_CYAN" "$C_RESET"
      read -r post_action
      if [ "$post_action" != "s" ] && [ "$post_action" != "S" ]; then
        # If the USB stick is still attached, perform a normal systemd reboot; if the user already
        # pulled the live USB stick, reboot directly via kernel sysrq using shell builtins only so
        # no SquashFS `/nix/store` block reads (-EIO / -5) occur.
        if [ -r /nix/.ro-store ] && head -c 1 /run/current-system/sw/bin/systemctl >/dev/null 2>&1; then
          systemctl reboot 2>/dev/null || {
            printf 's\n' > /proc/sysrq-trigger 2>/dev/null || true
            printf 'u\n' > /proc/sysrq-trigger 2>/dev/null || true
            printf 'b\n' > /proc/sysrq-trigger 2>/dev/null || true
          }
        else
          printf 's\n' > /proc/sysrq-trigger 2>/dev/null || true
          printf 'u\n' > /proc/sysrq-trigger 2>/dev/null || true
          printf 'b\n' > /proc/sysrq-trigger 2>/dev/null || true
        fi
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
