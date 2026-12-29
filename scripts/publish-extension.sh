#!/usr/bin/env bash
# Publish a signed MinOS EROFS System Extension into ~/UXP-Shared/os using the same
# ML-DSA-65 OS Release Publisher seed (`~/.config/uxp/os-publisher/publisher.seed`).
#
# Usage:
#   ./scripts/publish-extension.sh \
#     --name tailscale \
#     --revision 1 \
#     --bundle /path/to/bundle \
#     [--isa-level x86-64-v3] \
#     [--os-generation 42 --kernel-uname 6.12.7] \
#     [--os-abi 26.05] \
#     [--repo ~/UXP-Shared/os] \
#     [--seed ~/.config/uxp/os-publisher/publisher.seed]
#
# A bundle is what nixos/lib/extension-builder.nix builds, e.g. `nix build .#dev-core`. Without one,
# pass --paths-file and, if needed, --exports and --metadata. `--arch any` is for data only.
set -euo pipefail

REPO_DIR="${HOME}/UXP-Shared/os"
SEED_FILE="${HOME}/.config/uxp/os-publisher/publisher.seed"
UXP_BOOT="${UXP_BOOT:-uxp-boot}"

EXTRA_ARGS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --repo)
      REPO_DIR="$2"
      shift 2
      ;;
    --bundle)
      EXTRA_ARGS+=(--paths-file "$2/store-paths" --exports "$2/exports.json" --metadata "$2/metadata.json")
      shift 2
      ;;
    --seed)
      SEED_FILE="$2"
      shift 2
      ;;
    *)
      EXTRA_ARGS+=("$1")
      shift
      ;;
  esac
done

if [[ ! -r "$SEED_FILE" ]]; then
  echo "error: publisher seed not found at $SEED_FILE (run ./scripts/generate-keys.sh first)" >&2
  exit 1
fi

exec "$UXP_BOOT" ext publish \
  --repo "$REPO_DIR" \
  --seed "$SEED_FILE" \
  "${EXTRA_ARGS[@]}"
