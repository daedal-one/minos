#!/bin/sh
# Build MinOS boot artifacts in the Nix container, export the closure via distd-snix,
# and boot MinOS over authenticated distd QUIC -> Snix virtiofs in QEMU TCG.
set -eu
minos_repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
distd_snix_repo=${DISTD_SNIX_REPO:-"$(dirname -- "$minos_repo")/distd-snix"}
context=${DISTD_DOCKER_CONTEXT:-colima-distd-snix}
container=${DISTD_NIX_CONTAINER:-distd-snix-nix}

if [ ! -d "$distd_snix_repo" ]; then
    echo "Missing sibling distd-snix repo at: $distd_snix_repo" >&2
    exit 1
fi

mkdir -p "$distd_snix_repo/.lab"
run=$(mktemp -d "$distd_snix_repo/.lab/boot-run-minos-XXXXXX")
echo "Preparing MinOS distd boot artifacts in: $run"

# Stream MinOS source (excluding target/ and .git/) into the Nix container and build .#boot-artifacts
docker --context "$context" exec "$container" sh -c 'rm -rf /tmp/minos-build && mkdir -p /tmp/minos-build'
COPYFILE_DISABLE=1 tar -C "$minos_repo" --no-xattrs --exclude=./target --exclude=./.git -cf - . \
    | docker --context "$context" exec -i "$container" tar -C /tmp/minos-build -xf -

if ! docker --context "$context" exec "$container" sh -c '
    set -eu
    cd /tmp/minos-build
    nix --extra-experimental-features "nix-command flakes" build path:/tmp/minos-build#boot-artifacts --out-link /tmp/minos-boot-artifacts
' > "$run/nix-build.log" 2>&1; then
    tail -80 "$run/nix-build.log" >&2
    exit 1
fi

for name in kernel initrd boot.json; do
    docker --context "$context" cp -L "$container:/tmp/minos-boot-artifacts/$name" "$run/$name"
done

python3 "$distd_snix_repo/scripts/export-closure.py" \
    --docker-context "$context" \
    --docker-container "$container" \
    --output "$run/bundle" \
    /tmp/minos-boot-artifacts/system > "$run/export.json"

echo "Booting MinOS via authenticated distd QUIC -> Snix virtiofs -> QEMU TCG..."
DISTD_BOOT_RUN_DIR="$run" "$distd_snix_repo/scripts/test-boot-linux.sh"
