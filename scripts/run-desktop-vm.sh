#!/bin/sh
# Build and launch the interactive graphical MinOS COSMIC desktop VM.
# Exposes VNC on 127.0.0.1:5900 (connect with macOS Screen Sharing: open vnc://127.0.0.1:5900).
set -eu
minos_repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
context=${DISTD_DOCKER_CONTEXT:-colima-distd-snix}
container=${DISTD_NIX_CONTAINER:-distd-snix-nix}
vnc_port=${MINOS_VNC_PORT:-5900}

echo "Syncing MinOS sources to $container..."
docker --context "$context" exec "$container" sh -c 'rm -rf /tmp/minos-build && mkdir -p /tmp/minos-build'
COPYFILE_DISABLE=1 tar -C "$minos_repo" --no-xattrs --exclude=./target --exclude=./.git -cf - . \
    | docker --context "$context" exec -i "$container" tar -C /tmp/minos-build -xf -

echo "Building MinOS graphical COSMIC VM (.#desktop-vm)..."
docker --context "$context" exec "$container" sh -c '
    set -eu
    cd /tmp/minos-build
    nix --extra-experimental-features "nix-command flakes" build path:/tmp/minos-build#desktop-vm --out-link /tmp/minos-desktop-vm
'

echo "Launching MinOS graphical VM with VNC on 127.0.0.1:${vnc_port}..."
echo "Connect from macOS with: open vnc://127.0.0.1:${vnc_port}"
docker --context "$context" run --rm -it \
    --mount type=volume,src=distd-snix-nix-store,dst=/nix \
    -p "127.0.0.1:${vnc_port}:5900" \
    -e QEMU_OPTS="-vnc 0.0.0.0:0 -device virtio-gpu-pci" \
    nixos/nix sh -c '/tmp/minos-desktop-vm/bin/run-minos-desktop-vm || $(ls -d /nix/store/*-nixos-vm/bin/run-minos-desktop-vm | tail -n 1)'
