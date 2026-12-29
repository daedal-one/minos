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
if [ -d "$MINOS_REPO/../cosmic-greeter-src" ]; then
  COSMIC_GREETER_REPO="$(CDPATH= cd -P -- "$MINOS_REPO/../cosmic-greeter-src" && pwd -P)"
else
  COSMIC_GREETER_REPO="$(CDPATH= cd -P -- "$MINOS_REPO/../cosmic-greeter" && pwd -P)"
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

# An image refuses updates signed with a key that it does not know, so a release signed with such a
# key would be the last one that its computers accept.
if ! cat "$MINOS_REPO"/nixos/keys/*.pub | grep -qxF -- "$(cat "$PUBLISHER_DIR/publisher.pub")"; then
  echo "Error: $PUBLISHER_DIR/publisher.pub is not in $MINOS_REPO/nixos/keys, so this image would refuse later updates." >&2
  echo "To build MinOS with your own key, replace nixos/keys/minos-publisher.pub with it." >&2
  echo "To change the key of installed computers, see \"Changing the key\" in docs/minos-command.md." >&2
  exit 1
fi

if [ "$(uname -s)" != "Linux" ] && [ -z "$REMOTE_HOST" ]; then
  REMOTE_HOST="${MINOS_REMOTE_HOST:-carlo@dsh-dev}"
fi

if [ -z "$REMOTE_HOST" ]; then
  # Native Linux build + OS Publisher ML-DSA-65 sign + publish into UXP shared repo
  WORK="$(mktemp -d /tmp/minos-publish-XXXXXX)"
  trap 'rm -rf "$WORK"' EXIT

  echo "[1/3] Building MinOS bare-metal closure, initrd, and uxp-boot for $ARCH..."
  NIX_FLAGS=(--impure --no-write-lock-file --override-input uxp "path:$UXP_REPO" --override-input cosmic-greeter "path:$COSMIC_GREETER_REPO" --max-jobs 1 --cores 4)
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
  STUB_DRV="$(nix eval --raw --impure --no-write-lock-file --override-input uxp "path:$UXP_REPO" --override-input cosmic-greeter "path:$COSMIC_GREETER_REPO" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.pkgs.systemd.outPath")"
  nix build "${NIX_FLAGS[@]}" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.pkgs.systemdUkify" --out-link "$WORK/ukify"
  BASE_PARAMS="$(nix eval --raw --impure --no-write-lock-file --override-input uxp "path:$UXP_REPO" --override-input cosmic-greeter "path:$COSMIC_GREETER_REPO" --apply 'ps: builtins.concatStringsSep " " (builtins.filter (p: !(builtins.substring 0 10 p == "minos.gen=") && !(builtins.substring 0 10 p == "minos.cid=")) ps)' "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.config.boot.kernelParams")"
  UNAME_VER="$(nix eval --raw --impure --no-write-lock-file --override-input uxp "path:$UXP_REPO" --override-input cosmic-greeter "path:$COSMIC_GREETER_REPO" "path:$MINOS_REPO#nixosConfigurations.minos-bare-metal-${ARCH%-linux}.config.boot.kernelPackages.kernel.modDirVersion")"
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
  ssh "$REMOTE_HOST" "mkdir -p '$REMOTE_BASE/minos' '$REMOTE_BASE/uxp-src' '$REMOTE_BASE/cosmic-greeter-src' && chmod 0700 '$REMOTE_BASE' '$REMOTE_KEYS'"
  rsync -az --delete --exclude target --exclude .git --exclude .vm --exclude .keys --exclude .update-repo --exclude '*.iso' "$MINOS_REPO/" "$REMOTE_HOST:$REMOTE_BASE/minos/"
  rsync -az --delete --exclude '*/target' --exclude .git --exclude 'uxp-macos/.build' --exclude 'uxp-macos/build' "$UXP_REPO/" "$REMOTE_HOST:$REMOTE_BASE/uxp-src/"
  rsync -az --delete --exclude target --exclude .git "$COSMIC_GREETER_REPO/" "$REMOTE_HOST:$REMOTE_BASE/cosmic-greeter-src/"
  rsync -az --chmod=F600,D700 "$PUBLISHER_DIR/" "$REMOTE_HOST:$REMOTE_KEYS/"
  if [ -d "$REPO_DIR" ] && ! ssh "$REMOTE_HOST" "[ -f '$REMOTE_REPO/channels/$ARCH/$CHANNEL.json' ]"; then
    echo "Seeding remote repo cache ($REMOTE_HOST:$REMOTE_REPO) from local $REPO_DIR..."
    rsync -a "${RSYNC_PROGRESS[@]}" "$REPO_DIR/" "$REMOTE_HOST:$REMOTE_REPO/"
  fi

  ssh "$REMOTE_HOST" "chmod +x '$REMOTE_BASE/minos/scripts/publish-update.sh' && '$REMOTE_BASE/minos/scripts/publish-update.sh' --gen '$GEN' --publisher-keys '$REMOTE_KEYS' --repo '$REMOTE_REPO' --channel '$CHANNEL' --arch '$ARCH'"
  # Immediately scrub the OS Publisher seed from the remote builder after signing
  ssh "$REMOTE_HOST" "rm -rf '$REMOTE_KEYS'"

  echo "Syncing published Generation $GEN delta to local $REPO_DIR..."
  mkdir -p "$REPO_DIR/channels/$ARCH" "$REPO_DIR/releases" "$REPO_DIR/manifests" "$REPO_DIR/images" "$REPO_DIR/ukis" "$REPO_DIR/blobs"
  chmod -f u+w "$REPO_DIR/ukis/"*.efi 2>/dev/null || true

  # 1. Fetch tiny release statement + publisher key first to learn Generation $GEN's root_cid
  rsync -rlzW --chmod=Du+rwx,Fu+rw \
    "$REMOTE_HOST:$REMOTE_REPO/publisher.pub" \
    "$REPO_DIR/publisher.pub"
  rsync -rlzW --chmod=Du+rwx,Fu+rw \
    "$REMOTE_HOST:$REMOTE_REPO/releases/gen-$GEN.json" \
    "$REPO_DIR/releases/gen-$GEN.json"

  ROOT_CID="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["statement"]["root_cid"])' "$REPO_DIR/releases/gen-$GEN.json")"

  # 2. Fetch the generation manifest (+ compressed `.json.gz` companion) if not already present locally
  if [ ! -s "$REPO_DIR/manifests/$ROOT_CID.json.gz" ]; then
    rsync -rlW --chmod=Du+rwx,Fu+rw \
      "$REMOTE_HOST:$REMOTE_REPO/manifests/$ROOT_CID.json.gz" \
      "$REPO_DIR/manifests/$ROOT_CID.json.gz" 2>/dev/null || true
  fi
  if [ ! -s "$REPO_DIR/manifests/$ROOT_CID.json" ]; then
    if [ -s "$REPO_DIR/manifests/$ROOT_CID.json.gz" ]; then
      gzip -dc "$REPO_DIR/manifests/$ROOT_CID.json.gz" > "$REPO_DIR/manifests/$ROOT_CID.json.tmp" \
        && mv "$REPO_DIR/manifests/$ROOT_CID.json.tmp" "$REPO_DIR/manifests/$ROOT_CID.json"
    else
      rsync -rlzW --chmod=Du+rwx,Fu+rw \
        "$REMOTE_HOST:$REMOTE_REPO/manifests/$ROOT_CID.json" \
        "$REPO_DIR/manifests/$ROOT_CID.json"
    fi
  fi

  # 3. Compute exact missing CAS blobs + generation artifacts locally in <0.7s so rsync never
  # crawls 100k+ historical blobs across old generations and progress reflects true delta bytes.
  EFI_ARCH="x64"
  [ "$ARCH" = "aarch64-linux" ] && EFI_ARCH="aa64"
  DELTA_LIST="$(mktemp /tmp/minos-sync-delta-XXXXXX)"
  python3 - "$REPO_DIR" "$ROOT_CID" "$GEN" "$EFI_ARCH" > "$DELTA_LIST" <<'PY'
import json, os, sys

repo_dir, root_cid, gen, efi_arch = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
manifest_path = os.path.join(repo_dir, "manifests", f"{root_cid}.json")
with open(manifest_path, "r", encoding="utf-8") as f:
    manifest = json.load(f)

needed = []
erofs_gz_rel = f"images/{root_cid}.erofs.gz"
if not os.path.isfile(os.path.join(repo_dir, erofs_gz_rel)):
    needed.append(erofs_gz_rel)

erofs_rel = f"images/{root_cid}.erofs"
erofs_local = os.path.join(repo_dir, erofs_rel)
if not (os.path.isfile(erofs_local) and os.path.getsize(erofs_local) == manifest.get("erofs_size", -1)):
    needed.append(erofs_rel)

for rel in (f"ukis/minos-gen{gen}.efi", "ukis/minos-rescue.efi", f"ukis/systemd-boot{efi_arch}.efi"):
    needed.append(rel)

have_blobs = set()
blobs_root = os.path.join(repo_dir, "blobs")
if os.path.isdir(blobs_root):
    for shard in os.scandir(blobs_root):
        if shard.is_dir(follow_symlinks=False):
            for entry in os.scandir(shard.path):
                if not entry.name.startswith("."):
                    have_blobs.add(entry.name)

missing_blobs = 0
missing_blob_bytes = 0
for b in manifest.get("blobs", []):
    cid = b["cid"]
    if cid in have_blobs:
        continue
    sz = b["size"]
    needed.append(f"blobs/{cid[:2]}/{cid}")
    missing_blobs += 1
    missing_blob_bytes += sz

# Same naming as `PatchEntry::rel_path` in crates/uxp-boot/src/patch.rs.
missing_patches = 0
for p in manifest.get("patches", []):
    name = ".".join([p["target"], *(base[:16] for base in p["bases"]), "zst"])
    rel = f"patches/{p['target'][:2]}/{name}"
    local = os.path.join(repo_dir, rel)
    if not (os.path.isfile(local) and os.path.getsize(local) == p["size"]):
        needed.append(rel)
        missing_patches += 1

sys.stderr.write(
    f"  Delta for Gen {gen}: {missing_blobs}/{len(manifest.get('blobs', []))} new CAS blobs "
    f"({missing_blob_bytes / (1024 * 1024):.1f} MiB) + {missing_patches} patches + EROFS/UKIs\n"
)
for item in needed:
    print(item)
PY

  if [ -s "$DELTA_LIST" ]; then
    rsync -rlzW --chmod=Du+rwx,Fu+rw --files-from="$DELTA_LIST" "${RSYNC_PROGRESS[@]}" \
      "$REMOTE_HOST:$REMOTE_REPO/" "$REPO_DIR/"
  fi
  rm -f "$DELTA_LIST"

  # 4. Publish channel pointer atomically LAST once every blob, EROFS image, and UKI is on disk
  rsync -rlzW --chmod=Du+rwx,Fu+rw \
    "$REMOTE_HOST:$REMOTE_REPO/channels/$ARCH/$CHANNEL.json" \
    "$REPO_DIR/channels/$ARCH/$CHANNEL.json"
fi

if [ -n "$SYNC_DEST" ]; then
  echo "Mirroring UXP OS repository to $SYNC_DEST..."
  rsync -az --delay-updates "$REPO_DIR/" "$SYNC_DEST/"
fi

echo ""
echo "Published Generation $GEN into personal UXP fabric OS share:"
echo "  Local path : $REPO_DIR"
echo "  UXP fabric : /uxp/dev/<this-device>/fs/os  (auto-discovered by paired MinOS machines)"
