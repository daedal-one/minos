#!/usr/bin/env bash
# Generate the dedicated post-quantum ML-DSA-65 OS Release Publisher keypair (`publisher.seed` +
# `publisher.pub`).
#
# Architectural separation:
#   - This OS Release Publisher keypair is CRYPTOGRAPHICALLY DISTINCT from your UXP Fabric Admin /
#     Root key (`~/.config/uxp` or `~/Library/Application Support/UXP`), even when you control both
#     key sets yourself today. In the future an OS release publisher and a UXP fabric administrator
#     need not be the same principal.
#   - UEFI Secure Boot `PK` / `KEK` / `db` keys are NOT generated here: every physical MinOS target
#     machine generates its own hardware-local Secure Boot keys on-device during installation and
#     escrows their fingerprints + LUKS2 recovery key into your UXP fabric vault.
#
# Usage:
#   ./scripts/generate-keys.sh [OUT_DIR]
set -euo pipefail

MINOS_REPO="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
DEFAULT_PUBLISHER_DIR="${MINOS_OS_PUBLISHER_DIR:-$HOME/.config/uxp/os-publisher}"
OUT_DIR="${1:-$DEFAULT_PUBLISHER_DIR}"

if [ "${1:-}" = "--help" ] || [ "${1:-}" = "-h" ]; then
  echo "Usage: $0 [OUT_DIR]  (default: ~/.config/uxp/os-publisher)"
  exit 0
fi

umask 077
mkdir -p "$OUT_DIR"
chmod 0700 "$OUT_DIR"

if [ ! -f "$OUT_DIR/publisher.seed" ]; then
  echo "Generating dedicated ML-DSA-65 MinOS Release Publisher keypair in $OUT_DIR..."
  if command -v uxp-boot >/dev/null 2>&1; then
    uxp-boot keygen --out "$OUT_DIR"
  else
    cargo run --quiet \
      --manifest-path "$MINOS_REPO/Cargo.toml" \
      --target-dir "${CARGO_TARGET_DIR:-/tmp/minos-target}" \
      -p uxp-boot -- keygen --out "$OUT_DIR"
  fi
else
  echo "Keeping existing ML-DSA-65 OS Release Publisher keypair in $OUT_DIR"
fi

echo ""
echo "OS Release Publisher keypair ready (separate from UXP Fabric Admin key):"
echo "  Public key  : $OUT_DIR/publisher.pub"
echo "  Secret seed : $OUT_DIR/publisher.seed"
