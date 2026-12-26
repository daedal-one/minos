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

    uxp_override=""
    if [ -d "$minos_repo/../UXP" ]; then
        echo "Syncing UXP sources to $container..."
        docker --context "$context" exec "$container" sh -c 'rm -rf /tmp/UXP && mkdir -p /tmp/UXP'
        COPYFILE_DISABLE=1 tar -C "$minos_repo/../UXP" --no-xattrs \
            --exclude=target --exclude=.build --exclude=build --exclude=.git \
            --exclude='*.pdf' --exclude=uxp_spec.txt -cf - . \
            | docker --context "$context" exec -i "$container" tar -C /tmp/UXP -xf -
        uxp_override="--override-input uxp path:/tmp/UXP --no-write-lock-file"
    fi
    if [ -d "$minos_repo/../cosmic-greeter" ]; then
        echo "Syncing cosmic-greeter sources to $container..."
        docker --context "$context" exec "$container" sh -c 'rm -rf /tmp/cosmic-greeter && mkdir -p /tmp/cosmic-greeter'
        COPYFILE_DISABLE=1 tar -C "$minos_repo/../cosmic-greeter" --no-xattrs \
            --exclude=target --exclude=.git -cf - . \
            | docker --context "$context" exec -i "$container" tar -C /tmp/cosmic-greeter -xf -
        uxp_override="$uxp_override --override-input cosmic-greeter path:/tmp/cosmic-greeter --no-write-lock-file"
    fi

    echo "Building MinOS graphical COSMIC HVF artifacts (.#desktop-hvf-artifacts)..."
    docker --context "$context" exec "$container" sh -c "
        set -eu
        cd /tmp/minos-build
        nix --extra-experimental-features \"nix-command flakes\" build --impure $uxp_override path:/tmp/minos-build#desktop-hvf-artifacts --out-link /tmp/minos-desktop-hvf
    "

    echo "Exporting kernel, initrd, disk.img, and cmdline to $vm_dir..."
    for f in kernel initrd cmdline disk.img; do
        docker --context "$context" cp -L "$container:/tmp/minos-desktop-hvf/$f" "$vm_dir/$f"
    done
    chmod u+w "$vm_dir/disk.img"
fi

cmdline=$(cat "$vm_dir/cmdline")

# UXP clipboard bridge (ipc/clip/current): QEMU -display cocoa has no SPICE clipboard, so a
# tiny host peer serves the macOS pasteboard on 127.0.0.1:7390 (the guest's 10.0.2.2) and the
# shared session token reaches the guest through QEMU fw_cfg. Legacy fallback now that uxp-agent
# handles ipc/clip/current; enable with MINOS_CLIPBOARD=1.
clip_args=""
clipd_pid=""
if [ "${MINOS_CLIPBOARD:-0}" = "1" ]; then
    clipd=${UXP_CLIPD:-"$vm_dir/tools/bin/uxp-clipd"}
    if [ ! -x "$clipd" ]; then
        echo "Building the macOS uxp-clipd host peer..."
        cargo install --quiet --locked --path "$minos_repo/crates/uxp-clipd" --root "$vm_dir/tools"
    fi
    token_file=$("$clipd" token)
    if nc -z 127.0.0.1 7390 2>/dev/null; then
        echo "uxp-clipd host peer already listening on 127.0.0.1:7390; reusing it."
    else
        mkdir -p "$vm_dir/uxp"
        "$clipd" host --uxp-root "$vm_dir/uxp" 2>>"$vm_dir/uxp-clipd.log" &
        clipd_pid=$!
        echo "uxp-clipd host peer started (pid $clipd_pid, log $vm_dir/uxp-clipd.log)."
    fi
    clip_args="-fw_cfg name=opt/minos/uxp-clip-token,file=$token_file"
fi
cleanup() { [ -n "$clipd_pid" ] && kill "$clipd_pid" 2>/dev/null || true; }
trap cleanup EXIT INT TERM

# 2560x1600 renders at 1280x800 logical points on a 2x Retina Mac with 1:1 pointer mapping
# (avoid `zoom-to-fit=on` with `usb-tablet`, which causes spurious clicks / dismissing popups).
xres=${MINOS_XRES:-2560}
yres=${MINOS_YRES:-1600}

echo "Launching MinOS COSMIC natively with Apple Silicon HVF (${xres}x${yres}, login: minos / minos)..."
# shellcheck disable=SC2086 # clip_args is intentionally word-split
qemu-system-aarch64 \
    -machine virt,accel=hvf,highmem=on \
    -cpu host \
    -smp 4 \
    -m 4096 \
    -kernel "$vm_dir/kernel" \
    -initrd "$vm_dir/initrd" \
    -append "$cmdline" \
    -drive "file=$vm_dir/disk.img,if=virtio,format=raw,readonly=on" \
    -netdev "user,id=net0,hostfwd=udp:127.0.0.1:${MINOS_UXP_HOST_PORT:-7444}-:7443,hostfwd=udp:127.0.0.1:${MINOS_UXP_PAIR_HOST_PORT:-7445}-:7445" \
    -device virtio-net-pci,netdev=net0 \
    -device "virtio-gpu-pci,xres=${xres},yres=${yres}" \
    -device qemu-xhci \
    -device usb-kbd \
    -device usb-tablet \
    $clip_args \
    -display cocoa \
    -serial "${MINOS_SERIAL:-mon:stdio}"
