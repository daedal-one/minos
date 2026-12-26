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

MINOS_REPO="$(CDPATH= cd -P -- "$(dirname -- "$0")/.." && pwd -P)"
UXP_REPO="$(CDPATH= cd -P -- "$MINOS_REPO/../UXP" && pwd -P)"
COSMIC_GREETER_REPO="$(CDPATH= cd -P -- "$MINOS_REPO/../cosmic-greeter" && pwd -P)"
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

RSYNC_PROGRESS=(--progress)
if rsync --info=progress2 --version >/dev/null 2>&1; then
  RSYNC_PROGRESS=(--info=progress2)
fi

# 1. Ensure an OS-Publisher-signed repository exists in ~/UXP-Shared/os
if [ ! -f "$REPO_DIR/channels/x86_64-linux/stable.json" ] && [ ! -f "$REPO_DIR/releases/gen-1.json" ]; then
  if [ -n "$REMOTE_HOST" ] && ssh "$REMOTE_HOST" '[ -f "$HOME/.cache/minos-os-repo/channels/x86_64-linux/stable.json" ] || [ -f "$HOME/.cache/minos-os-repo/releases/gen-1.json" ]'; then
    REMOTE_REPO="$(ssh "$REMOTE_HOST" 'printf "%s" "$HOME/.cache/minos-os-repo"')"
    echo "Resuming signed OS repository sync from remote cache ($REMOTE_HOST:$REMOTE_REPO) -> $REPO_DIR..."
    mkdir -p "$REPO_DIR"
    rsync -a "${RSYNC_PROGRESS[@]}" "$REMOTE_HOST:$REMOTE_REPO/" "$REPO_DIR/"
  else
    echo "Publishing OS-Publisher-signed Generation 1 repository into $REPO_DIR..."
    if [ -n "$REMOTE_HOST" ]; then
      "$MINOS_REPO/scripts/publish-update.sh" --gen 1 --publisher-keys "$PUBLISHER_DIR" --repo "$REPO_DIR" --remote "$REMOTE_HOST"
    else
      "$MINOS_REPO/scripts/publish-update.sh" --gen 1 --publisher-keys "$PUBLISHER_DIR" --repo "$REPO_DIR"
    fi
  fi
fi

# 2. Build the bootable x86_64 zero-setup USB appliance installer ISO
REPO_ABS="$(CDPATH= cd -- "$REPO_DIR" && pwd)"
if [ -z "$REMOTE_HOST" ]; then
  echo "Building bootable x86_64 zero-setup USB installer ISO..."
  ISO_OUT="$(MINOS_INSTALLER_REPO="$REPO_ABS" nix build --no-link --print-out-paths --impure \
    --no-write-lock-file \
    --override-input uxp "path:$UXP_REPO" \
    --override-input cosmic-greeter "path:$COSMIC_GREETER_REPO" \
    "path:$MINOS_REPO#packages.x86_64-linux.installer-iso"
  )"
  cp -f "$ISO_OUT"/iso/*.iso "$OUT_ISO"
  chmod 0644 "$OUT_ISO"
else
  echo "Building bootable x86_64 zero-setup USB installer ISO on $REMOTE_HOST..."
  REMOTE_REPO="$(ssh "$REMOTE_HOST" 'mkdir -p "$HOME/.cache/minos-os-repo" && printf "%s" "$HOME/.cache/minos-os-repo"')"
  REMOTE_BASE="$(ssh "$REMOTE_HOST" "umask 077 && mktemp -d /tmp/minos-release-build-XXXXXX")"
  trap 'ssh "$REMOTE_HOST" "rm -rf '\''$REMOTE_BASE'\''" >/dev/null 2>&1 || true' EXIT ERR INT TERM
  ssh "$REMOTE_HOST" "mkdir -p '$REMOTE_BASE/minos' '$REMOTE_BASE/uxp-src' '$REMOTE_BASE/cosmic-greeter-src' && chmod 0700 '$REMOTE_BASE'"
  rsync -az --delete --exclude target --exclude .git --exclude .vm --exclude .keys --exclude .update-repo --exclude '*.iso' "$MINOS_REPO/" "$REMOTE_HOST:$REMOTE_BASE/minos/"
  rsync -az --delete --exclude '*/target' --exclude .git --exclude 'uxp-macos/.build' --exclude 'uxp-macos/build' "$UXP_REPO/" "$REMOTE_HOST:$REMOTE_BASE/uxp-src/"
  rsync -az --delete --exclude target --exclude .git "$COSMIC_GREETER_REPO/" "$REMOTE_HOST:$REMOTE_BASE/cosmic-greeter-src/"
  LOCAL_GEN="$(sed -n 's/.*"latest_generation"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$REPO_ABS/channels/x86_64-linux/stable.json" 2>/dev/null | head -n1)"
  REMOTE_GEN="$(ssh "$REMOTE_HOST" "sed -n 's/.*\"latest_generation\"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' '$REMOTE_REPO/channels/x86_64-linux/stable.json' 2>/dev/null | head -n1")"
  LOCAL_GEN="${LOCAL_GEN:-0}"
  REMOTE_GEN="${REMOTE_GEN:-0}"
  LOCAL_REPO_SIG="$(cat "$REPO_ABS/channels/x86_64-linux/stable.json" "$REPO_ABS/releases/gen-${LOCAL_GEN}.json" 2>/dev/null || true)"
  REMOTE_REPO_SIG="$(ssh "$REMOTE_HOST" "cat '$REMOTE_REPO/channels/x86_64-linux/stable.json' '$REMOTE_REPO/releases/gen-${REMOTE_GEN}.json' 2>/dev/null || true")"
  if [ "$REMOTE_GEN" -gt "$LOCAL_GEN" ]; then
    echo "Remote cache ($REMOTE_REPO) has newer Generation $REMOTE_GEN (local has Generation $LOCAL_GEN) — syncing remote -> local $REPO_ABS first..."
    chmod -f u+w "$REPO_ABS/ukis/"*.efi 2>/dev/null || true
    rsync -a --chmod=Du+rwx,Fu+rw "${RSYNC_PROGRESS[@]}" "$REMOTE_HOST:$REMOTE_REPO/" "$REPO_ABS/"
    ACTIVE_GEN="$REMOTE_GEN"
  elif [ -z "$LOCAL_REPO_SIG" ] || [ "$LOCAL_REPO_SIG" != "$REMOTE_REPO_SIG" ]; then
    echo "Syncing local $REPO_ABS (Generation $LOCAL_GEN) -> remote cache ($REMOTE_REPO)..."
    ssh "$REMOTE_HOST" "chmod -f u+w '$REMOTE_REPO/ukis/'*.efi 2>/dev/null || true"
    rsync -a --chmod=Du+rwx,Fu+rw "${RSYNC_PROGRESS[@]}" "$REPO_ABS/" "$REMOTE_HOST:$REMOTE_REPO/"
    ACTIVE_GEN="$LOCAL_GEN"
  else
    ACTIVE_GEN="$LOCAL_GEN"
    echo "Remote repo cache ($REMOTE_REPO) already matches local signed OS channel (Generation $ACTIVE_GEN) — skipping upload!"
  fi
  echo "Embedding signed MinOS Generation $ACTIVE_GEN into USB installer ISO..."

  REMOTE_ISO="$(ssh "$REMOTE_HOST" "bash -s -- $(printf '%q' "$REMOTE_BASE") $(printf '%q' "$REMOTE_REPO")" <<'REMOTE_EOF'
set -euo pipefail
export PATH="/nix/var/nix/profiles/default/bin:$PATH"
REMOTE_DIR="$1"
REPO_CACHE="$2"
MINOS_INSTALLER_REPO="$REPO_CACHE" nix build --no-link --print-out-paths --impure --max-jobs 1 --cores 4 \
  --override-input uxp "path:$REMOTE_DIR/uxp-src" \
  --override-input cosmic-greeter "path:$REMOTE_DIR/cosmic-greeter-src" \
  --no-write-lock-file \
  "path:$REMOTE_DIR/minos#packages.x86_64-linux.installer-iso"
REMOTE_EOF
  )"
  REMOTE_ISO_FILE="$(ssh "$REMOTE_HOST" "ls $(printf '%q' "$REMOTE_ISO")/iso/*.iso | head -n1")"
  echo "Downloading installer ISO to $OUT_ISO..."
  rsync -a "${RSYNC_PROGRESS[@]}" "$REMOTE_HOST:$REMOTE_ISO_FILE" "$OUT_ISO"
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
