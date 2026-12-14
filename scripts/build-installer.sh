#!/usr/bin/env bash
# Build the Aeon-style zero-setup bootable x86_64 MinOS USB Appliance Installer ISO
# (`minos-installer-x86_64.iso`), embedding your OS-Publisher-signed Generation 1 repository.
#
# Secure Boot keys are NOT embedded in the ISO: every target physical machine generates its own
# unique hardware-local Secure Boot `PK` / `KEK` / `db` keys on-device during installation.
#
# Usage:
#   ./scripts/build-installer.sh [--publisher-keys ~/.config/uxp/os-publisher] [--repo ~/UXP-Shared/os] [--out ./minos-installer-x86_64.iso] [--remote carlo@dsh-dev]
set -euo pipefail

MINOS_REPO="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
UXP_REPO="$(CDPATH= cd -- "$MINOS_REPO/../UXP" && pwd)"
PUBLISHER_DIR="${MINOS_OS_PUBLISHER_DIR:-$HOME/.config/uxp/os-publisher}"
REPO_DIR="${UXP_SHARE_DIR:-$HOME/UXP-Shared}/os"
OUT_ISO="$MINOS_REPO/minos-installer-x86_64.iso"
REMOTE_HOST=""

while [ $# -gt 0 ]; do
  case "$1" in
    --publisher-keys|--keys) PUBLISHER_DIR="$2"; shift 2 ;;
    --repo) REPO_DIR="$2"; shift 2 ;;
    --out) OUT_ISO="$2"; shift 2 ;;
    --remote) REMOTE_HOST="$2"; shift 2 ;;
    -h|--help)
      echo "Usage: $0 [--publisher-keys ~/.config/uxp/os-publisher] [--repo ~/UXP-Shared/os] [--out ./minos-installer-x86_64.iso] [--remote carlo@dsh-dev]"
      exit 0
      ;;
    *) echo "Unknown flag: $1" >&2; exit 2 ;;
  esac
done

if [ "$(uname -s)" != "Linux" ] && [ -z "$REMOTE_HOST" ]; then
  REMOTE_HOST="${MINOS_REMOTE_HOST:-carlo@dsh-dev}"
fi

chmod +x "$MINOS_REPO/scripts/generate-keys.sh" "$MINOS_REPO/scripts/publish-update.sh"
if [ ! -f "$PUBLISHER_DIR/publisher.seed" ] && [ ! -f "$PUBLISHER_DIR/publisher/publisher.seed" ]; then
  "$MINOS_REPO/scripts/generate-keys.sh" "$PUBLISHER_DIR"
fi

# 1. Ensure Generation 1 OS-Publisher-signed repository exists in ~/UXP-Shared/os
if [ ! -f "$REPO_DIR/releases/gen-1.json" ]; then
  echo "Publishing OS-Publisher-signed Generation 1 repository into $REPO_DIR..."
  if [ -n "$REMOTE_HOST" ]; then
    "$MINOS_REPO/scripts/publish-update.sh" --gen 1 --publisher-keys "$PUBLISHER_DIR" --repo "$REPO_DIR" --remote "$REMOTE_HOST"
  else
    "$MINOS_REPO/scripts/publish-update.sh" --gen 1 --publisher-keys "$PUBLISHER_DIR" --repo "$REPO_DIR"
  fi
fi

# 2. Build the bootable x86_64 zero-setup USB appliance installer ISO
REPO_ABS="$(CDPATH= cd -- "$REPO_DIR" && pwd)"
if [ -z "$REMOTE_HOST" ]; then
  echo "Building bootable x86_64 zero-setup USB installer ISO..."
  ISO_OUT="$(nix build --no-link --print-out-paths --impure \
    --argstr flakePath "$MINOS_REPO" \
    --argstr repoPath "$REPO_ABS" \
    --expr '{ flakePath, repoPath }: ((builtins.getFlake ("path:" + flakePath)).lib.mkSignedInstallerIso { system = "x86_64-linux"; repoPath = /. + repoPath; }).config.system.build.isoImage'
  )"
  cp -f "$ISO_OUT"/iso/*.iso "$OUT_ISO"
  chmod 0644 "$OUT_ISO"
else
  echo "Building bootable x86_64 zero-setup USB installer ISO on $REMOTE_HOST..."
  REMOTE_BASE="$(ssh "$REMOTE_HOST" "umask 077 && mktemp -d /tmp/minos-release-build-XXXXXX")"
  trap 'ssh "$REMOTE_HOST" "rm -rf '\''$REMOTE_BASE'\''" >/dev/null 2>&1 || true' EXIT ERR INT TERM
  ssh "$REMOTE_HOST" "mkdir -p '$REMOTE_BASE/minos' '$REMOTE_BASE/uxp-src' '$REMOTE_BASE/repo' && chmod 0700 '$REMOTE_BASE'"
  rsync -az --delete --exclude target --exclude .git --exclude .vm --exclude .keys --exclude .update-repo "$MINOS_REPO/" "$REMOTE_HOST:$REMOTE_BASE/minos/"
  rsync -az --delete --exclude '*/target' --exclude .git --exclude 'uxp-macos/.build' --exclude 'uxp-macos/build' "$UXP_REPO/" "$REMOTE_HOST:$REMOTE_BASE/uxp-src/"
  rsync -az "$REPO_ABS/" "$REMOTE_HOST:$REMOTE_BASE/repo/"

  REMOTE_ISO="$(ssh "$REMOTE_HOST" "bash -s -- $(printf '%q' "$REMOTE_BASE")" <<'REMOTE_EOF'
set -euo pipefail
REMOTE_DIR="$1"
nix build --no-link --print-out-paths --impure --max-jobs 1 --cores 4 \
  --override-input uxp "path:$REMOTE_DIR/uxp-src" \
  --no-write-lock-file \
  --argstr flakePath "$REMOTE_DIR/minos" \
  --argstr repoPath "$REMOTE_DIR/repo" \
  --expr '{ flakePath, repoPath }: ((builtins.getFlake ("path:" + flakePath)).lib.mkSignedInstallerIso { system = "x86_64-linux"; repoPath = /. + repoPath; }).config.system.build.isoImage'
REMOTE_EOF
  )"
  REMOTE_ISO_FILE="$(ssh "$REMOTE_HOST" "ls $(printf '%q' "$REMOTE_ISO")/iso/*.iso | head -n1")"
  rsync -az --progress "$REMOTE_HOST:$REMOTE_ISO_FILE" "$OUT_ISO"
fi

echo ""
echo "================================================================"
echo " Bootable MinOS x86_64 Zero-Setup USB Installer ready:"
echo "   $OUT_ISO"
echo ""
echo " Flash to a USB drive:"
echo "   macOS : sudo dd if=$OUT_ISO of=/dev/rdiskN bs=4m status=progress && sync"
echo "   Linux : sudo dd if=$OUT_ISO of=/dev/sdX bs=4M status=progress oflag=sync"
echo "================================================================"
