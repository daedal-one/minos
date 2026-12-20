#!/usr/bin/env bash
# Build, ML-DSA-65-sign (with the dedicated OS Release Publisher key), and publish a MinOS
# bare-metal OS generation directly into your personal UXP fabric shared repository
# (`~/UXP-Shared/os`, exposed automatically to all paired devices at `/uxp/dev/<host>/fs/os`).
#
# Note on Secure Boot:
#   UKIs published here are canonical unsigned PE images committed by `ReleaseStatement.uki_hash`
#   under the OS Release Publisher's `ML-DSA-65` signature. Each physical MinOS machine verifies
#   the `ML-DSA-65` release signature + `uki_hash` FIRST, and only then locally PE-signs the UKI
#   with its own on-device Secure Boot `db.key` before staging to `/boot`.
#
# Usage:
#   ./scripts/publish-update.sh --gen 2 [--publisher-keys ~/.config/uxp/os-publisher] [--repo ~/UXP-Shared/os] [--remote carlo@dsh-dev]
set -euo pipefail

MINOS_REPO="$(CDPATH= cd -P -- "$(dirname -- "$0")/.." && pwd -P)"
if [ -d "$MINOS_REPO/../uxp-src" ]; then
  UXP_REPO="$(CDPATH= cd -P -- "$MINOS_REPO/../uxp-src" && pwd -P)"
else
  UXP_REPO="$(CDPATH= cd -P -- "$MINOS_REPO/../UXP" && pwd -P)"
fi
GEN=""
PUBLISHER_DIR="${MINOS_OS_PUBLISHER_DIR:-$HOME/.config/uxp/os-publisher}"
REPO_DIR="${UXP_SHARE_DIR:-$HOME/UXP-Shared}/os"
CHANNEL="stable"
ARCH="x86_64-linux"
REMOTE_HOST=""
SYNC_DEST=""

usage() {
  cat <<'EOF'
Usage: ./scripts/publish-update.sh --gen <N> [OPTIONS]

Options:
  --gen <N>                 Monotonic generation number to publish (required, e.g. 1, 2, 3...)
  --publisher-keys <DIR>    Dedicated ML-DSA-65 OS Release Publisher key dir (default: ~/.config/uxp/os-publisher)
  --repo <DIR>              UXP fabric shared OS repository directory (default: ~/UXP-Shared/os)
  --channel <NAME>          Target channel name (default: stable)
  --arch <SYSTEM>           Target Nix system (default: x86_64-linux)
  --remote <USER@HOST>      Build on remote Linux Nix builder (default on macOS: carlo@dsh-dev)
  --sync-to <DEST>          Optional rsync mirror (e.g. another always-on UXP fabric node's ~/UXP-Shared/os)
  -h, --help                Show this help message
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --gen) GEN="$2"; shift 2 ;;
    --publisher-keys|--keys) PUBLISHER_DIR="$2"; shift 2 ;;
    --repo) REPO_DIR="$2"; shift 2 ;;
    --channel) CHANNEL="$2"; shift 2 ;;
    --arch) ARCH="$2"; shift 2 ;;
    --remote) REMOTE_HOST="$2"; shift 2 ;;
    --sync-to) SYNC_DEST="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown flag: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [ -z "$GEN" ]; then
  echo "Error: --gen <N> is required." >&2
  usage >&2
  exit 2
fi

if ! [[ "$GEN" =~ ^[0-9]+$ ]]; then
  echo "Error: --gen must match ^[0-9]+$, got: $GEN" >&2
  exit 2
fi
if ! [[ "$CHANNEL" =~ ^[A-Za-z0-9._-]+$ ]]; then
  echo "Error: --channel must match ^[A-Za-z0-9._-]+$, got: $CHANNEL" >&2
  exit 2
fi
if ! [[ "$ARCH" =~ ^[A-Za-z0-9._-]+$ ]]; then
  echo "Error: --arch must match ^[A-Za-z0-9._-]+$, got: $ARCH" >&2
  exit 2
fi

# Support legacy `<dir>/publisher/publisher.seed` layout as well as `<dir>/publisher.seed`
if [ -f "$PUBLISHER_DIR/publisher/publisher.seed" ] && [ ! -f "$PUBLISHER_DIR/publisher.seed" ]; then
  PUBLISHER_DIR="$PUBLISHER_DIR/publisher"
fi

if [ ! -f "$PUBLISHER_DIR/publisher.seed" ]; then
  chmod +x "$MINOS_REPO/scripts/generate-keys.sh"
  "$MINOS_REPO/scripts/generate-keys.sh" "$PUBLISHER_DIR"
fi

if [ "$(uname -s)" != "Linux" ] && [ -z "$REMOTE_HOST" ]; then
  REMOTE_HOST="${MINOS_REMOTE_HOST:-carlo@dsh-dev}"
fi

if [ -z "$REMOTE_HOST" ]; then
  # Native Linux build + OS Publisher ML-DSA-65 sign + publish into UXP shared repo
  WORK="$(mktemp -d /tmp/minos-publish-XXXXXX)"
  trap 'rm -rf "$WORK"' EXIT

  echo "[1/3] Building MinOS bare-metal closure, initrd, and uxp-boot for $ARCH..."
  NIX_FLAGS=(--impure --no-write-lock-file --override-input uxp "path:$UXP_REPO" --max-jobs 1 --cores 4)
  nix build "${NIX_FLAGS[@]}" "path:$MINOS_REPO#packages.$ARCH.uxp-boot" --out-link "$WORK/uxp-boot"
  nix build "${NIX_FLAGS[@]}" "path:$MINOS_REPO#packages.$ARCH.bare-metal-erofs" --out-link "$WORK/erofs"
  nix build "${NIX_FLAGS[@]}" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.config.system.build.toplevel" --out-link "$WORK/toplevel"
  nix build "${NIX_FLAGS[@]}" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.config.system.build.initialRamdisk" --out-link "$WORK/initrd"
  nix build "${NIX_FLAGS[@]}" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.config.boot.kernelPackages.kernel" --out-link "$WORK/kernel"

  ROOT_CID="$(cat "$WORK/erofs/root-cid")"

  EFI_ARCH="x64"
  [ "$ARCH" = "aarch64-linux" ] && EFI_ARCH="aa64"
  KERNEL_IMG="$WORK/kernel/bzImage"
  [ "$ARCH" = "aarch64-linux" ] && KERNEL_IMG="$WORK/kernel/Image"

  echo "[2/3] Assembling canonical UKIs for generation $GEN (cid=$ROOT_CID)..."
  STUB_DRV="$(nix eval --raw --impure --no-write-lock-file --override-input uxp "path:$UXP_REPO" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.pkgs.systemd.outPath")"
  nix build "${NIX_FLAGS[@]}" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.pkgs.systemdUkify" --out-link "$WORK/ukify"
  BASE_PARAMS="$(nix eval --raw --impure --no-write-lock-file --override-input uxp "path:$UXP_REPO" --apply 'ps: builtins.concatStringsSep " " (builtins.filter (p: !(builtins.substring 0 10 p == "minos.gen=") && !(builtins.substring 0 10 p == "minos.cid=")) ps)' "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.config.boot.kernelParams")"
  UNAME_VER="$(nix eval --raw --impure --no-write-lock-file --override-input uxp "path:$UXP_REPO" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.config.boot.kernelPackages.kernel.modDirVersion")"
  STUB="$STUB_DRV/lib/systemd/boot/efi/linux${EFI_ARCH}.efi.stub"
  SDBOOT="$STUB_DRV/lib/systemd/boot/efi/systemd-boot${EFI_ARCH}.efi"
  CMDLINE="init=$(readlink -f "$WORK/toplevel")/init $BASE_PARAMS minos.gen=$GEN minos.cid=$ROOT_CID"

  "$WORK/ukify/bin/ukify" --version >/dev/null 2>&1 || true
  grep -Ev '^(PRETTY_NAME|SORT_KEY|VERSION_ID)=' "$WORK/toplevel/etc/os-release" > "$WORK/os-release-gen" || true
  cat >> "$WORK/os-release-gen" <<EOF
PRETTY_NAME="MinOS (Generation $GEN)"
SORT_KEY=minos
VERSION_ID=$GEN
EOF

  cat > "$WORK/os-release-rescue" <<'EOF'
ID=minos-rescue
NAME="MinOS Rescue"
PRETTY_NAME="MinOS Rescue Recovery (LUKS2 Recovery Key)"
SORT_KEY=zz-minos-rescue
VERSION_ID=0
EOF

  "$WORK/ukify/bin/ukify" build \
    --linux="$KERNEL_IMG" \
    --initrd="$WORK/initrd/initrd" \
    --stub="$STUB" \
    --os-release="@$WORK/os-release-gen" \
    --cmdline="$CMDLINE" \
    --uname="$UNAME_VER" \
    --output="$WORK/minos-gen${GEN}.efi"

  "$WORK/ukify/bin/ukify" build \
    --linux="$KERNEL_IMG" \
    --initrd="$WORK/initrd/initrd" \
    --stub="$STUB" \
    --os-release="@$WORK/os-release-rescue" \
    --cmdline="$CMDLINE minos.rescue=1 rd.systemd.unit=rescue.target rd.luks.options=tpm2-device=none" \
    --uname="$UNAME_VER" \
    --output="$WORK/minos-rescue.efi"

  echo "[3/3] Signing release with dedicated OS Publisher ML-DSA-65 key & publishing to $REPO_DIR..."
  mkdir -p "$REPO_DIR/ukis"
  "$WORK/uxp-boot/bin/uxp-boot" publish \
    --repo "$REPO_DIR" \
    --store-root /nix/store \
    --paths-file "$WORK/erofs/store-paths" \
    --uki "$WORK/minos-gen${GEN}.efi" \
    --rescue-uki "$WORK/minos-rescue.efi" \
    --gen "$GEN" \
    --channel "$CHANNEL" \
    --arch "$ARCH" \
    --seed "$PUBLISHER_DIR/publisher.seed"
  rm -f "$REPO_DIR/ukis/systemd-boot${EFI_ARCH}.efi"
  install -m 0644 "$SDBOOT" "$REPO_DIR/ukis/systemd-boot${EFI_ARCH}.efi"
else
  echo "Syncing MinOS + UXP sources to remote Linux builder ($REMOTE_HOST) and building Gen $GEN..."
  RSYNC_PROGRESS=(--progress)
  if rsync --info=progress2 --version >/dev/null 2>&1; then
    RSYNC_PROGRESS=(--info=progress2)
  fi
  REMOTE_REPO="$(ssh "$REMOTE_HOST" 'mkdir -p "$HOME/.cache/minos-os-repo" && printf "%s" "$HOME/.cache/minos-os-repo"')"
  REMOTE_KEYS="$(ssh "$REMOTE_HOST" "umask 077 && mktemp -d /tmp/minos-pubkeys-XXXXXX")"
  trap 'ssh "$REMOTE_HOST" "rm -rf '\''$REMOTE_KEYS'\''" >/dev/null 2>&1 || true' EXIT ERR INT TERM
  REMOTE_BASE="$(ssh "$REMOTE_HOST" "umask 077 && mktemp -d /tmp/minos-release-build-XXXXXX")"
  trap 'ssh "$REMOTE_HOST" "rm -rf '\''$REMOTE_KEYS'\'' '\''$REMOTE_BASE'\''" >/dev/null 2>&1 || true' EXIT ERR INT TERM
  ssh "$REMOTE_HOST" "mkdir -p '$REMOTE_BASE/minos' '$REMOTE_BASE/uxp-src' && chmod 0700 '$REMOTE_BASE' '$REMOTE_KEYS'"
  rsync -az --delete --exclude target --exclude .git --exclude .vm --exclude .keys --exclude .update-repo --exclude '*.iso' "$MINOS_REPO/" "$REMOTE_HOST:$REMOTE_BASE/minos/"
  rsync -az --delete --exclude '*/target' --exclude .git --exclude 'uxp-macos/.build' --exclude 'uxp-macos/build' "$UXP_REPO/" "$REMOTE_HOST:$REMOTE_BASE/uxp-src/"
  rsync -az --chmod=F600,D700 "$PUBLISHER_DIR/" "$REMOTE_HOST:$REMOTE_KEYS/"
  if [ -d "$REPO_DIR" ] && ! ssh "$REMOTE_HOST" "[ -f '$REMOTE_REPO/channels/$ARCH/$CHANNEL.json' ]"; then
    echo "Seeding remote repo cache ($REMOTE_HOST:$REMOTE_REPO) from local $REPO_DIR..."
    rsync -a "${RSYNC_PROGRESS[@]}" "$REPO_DIR/" "$REMOTE_HOST:$REMOTE_REPO/"
  fi

  ssh "$REMOTE_HOST" "chmod +x '$REMOTE_BASE/minos/scripts/publish-update.sh' && '$REMOTE_BASE/minos/scripts/publish-update.sh' --gen '$GEN' --publisher-keys '$REMOTE_KEYS' --repo '$REMOTE_REPO' --channel '$CHANNEL' --arch '$ARCH'"
  # Immediately scrub the OS Publisher seed from the remote builder after signing
  ssh "$REMOTE_HOST" "rm -rf '$REMOTE_KEYS'"

  echo "Syncing published Generation $GEN repository to local $REPO_DIR..."
  mkdir -p "$REPO_DIR"
  chmod -f u+w "$REPO_DIR/ukis/"*.efi 2>/dev/null || true
  rsync -a --chmod=Du+rwx,Fu+rw "${RSYNC_PROGRESS[@]}" "$REMOTE_HOST:$REMOTE_REPO/" "$REPO_DIR/"
fi

if [ -n "$SYNC_DEST" ]; then
  echo "Mirroring UXP OS repository to $SYNC_DEST..."
  rsync -az --delay-updates "$REPO_DIR/" "$SYNC_DEST/"
fi

echo ""
echo "Published Generation $GEN into personal UXP fabric OS share:"
echo "  Local path : $REPO_DIR"
echo "  UXP fabric : /uxp/dev/<this-device>/fs/os  (auto-discovered by paired MinOS machines)"
