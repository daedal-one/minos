#!/bin/sh
# Build the graphical MinOS COSMIC image in `distd-snix-nix` and boot it natively on
# Apple Silicon macOS using QEMU HVF (`-accel hvf -display cocoa`).
set -eu
minos_repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
context=${DISTD_DOCKER_CONTEXT:-colima-distd-snix}
container=${DISTD_NIX_CONTAINER:-distd-snix-nix}
vm_dir=${MINOS_VM_DIR:-"$minos_repo/.vm"}

if ! command -v qemu-system-aarch64 >/dev/null 2>&1; then
    echo "qemu-system-aarch64 not found. Install with: brew install qemu" >&2
    exit 1
fi

mkdir -p "$vm_dir"

if [ "${MINOS_SKIP_BUILD:-0}" != "1" ]; then
    echo "Syncing MinOS sources to $container..."
    docker --context "$context" exec "$container" sh -c 'rm -rf /tmp/minos-build && mkdir -p /tmp/minos-build'
    COPYFILE_DISABLE=1 tar -C "$minos_repo" --no-xattrs --exclude=./target --exclude=./.git --exclude=./.vm -cf - . \
        | docker --context "$context" exec -i "$container" tar -C /tmp/minos-build -xf -

    echo "Building MinOS graphical COSMIC HVF artifacts (.#desktop-hvf-artifacts)..."
    docker --context "$context" exec "$container" sh -c '
        set -eu
        cd /tmp/minos-build
        nix --extra-experimental-features "nix-command flakes" build --impure path:/tmp/minos-build#desktop-hvf-artifacts --out-link /tmp/minos-desktop-hvf
    '

    echo "Exporting kernel, initrd, disk.img, and cmdline to $vm_dir..."
    for f in kernel initrd cmdline disk.img; do
        docker --context "$context" cp -L "$container:/tmp/minos-desktop-hvf/$f" "$vm_dir/$f"
    done
    chmod u+w "$vm_dir/disk.img"
fi

cmdline=$(cat "$vm_dir/cmdline")
echo "Launching MinOS COSMIC natively with Apple Silicon HVF (login: minos / minos)..."
exec qemu-system-aarch64 \
    -machine virt,accel=hvf,highmem=on \
    -cpu host \
    -smp 4 \
    -m 4096 \
    -kernel "$vm_dir/kernel" \
    -initrd "$vm_dir/initrd" \
    -append "$cmdline" \
    -drive "file=$vm_dir/disk.img,if=virtio,format=raw,readonly=on" \
    -netdev user,id=net0 \
    -device virtio-net-pci,netdev=net0 \
    -device virtio-gpu-pci,xres=1440,yres=900 \
    -device qemu-xhci \
    -device usb-kbd \
    -device usb-tablet \
    -display cocoa \
    -serial mon:stdio
