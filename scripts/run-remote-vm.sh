#!/usr/bin/env bash
# Boot and connect to the x86_64 MinOS COSMIC image running under hardware KVM
# on a remote builder (default: carlo@dsh-dev) over an SSH-tunneled VNC session.
#
# Usage:
#   ./scripts/run-remote-vm.sh            # start VM (if not running) and open VNC
#   ./scripts/run-remote-vm.sh --restart  # reboot VM with latest build and open VNC
#   ./scripts/run-remote-vm.sh --stop     # stop the remote KVM VM
#   ./scripts/run-remote-vm.sh --status   # show remote VM status & tail serial log
set -euo pipefail

REMOTE_HOST="${MINOS_REMOTE_HOST:-carlo@dsh-dev}"
REMOTE_OUT="${MINOS_REMOTE_OUT:-/home/carlo/minos-out-x86_64}"
LOCAL_VNC_PORT="${MINOS_VNC_PORT:-5901}"
REMOTE_VNC_DISPLAY="${MINOS_REMOTE_VNC_DISPLAY:-1}"
REMOTE_VNC_PORT=$((5900 + REMOTE_VNC_DISPLAY))
VNC_PASSWORD="${MINOS_VNC_PASSWORD:-minos}"
XRES="${MINOS_XRES:-1920}"
YRES="${MINOS_YRES:-1200}"
CPUS="${MINOS_VM_CPUS:-6}"
MEM="${MINOS_VM_MEM:-8192}"

ACTION="connect"
case "${1:-}" in
  --restart) ACTION="restart" ;;
  --stop)    ACTION="stop" ;;
  --status)  ACTION="status" ;;
  "")        ;;
  *)
    echo "Usage: $0 [--restart|--stop|--status]" >&2
    exit 2
    ;;
esac

stop_remote_vm() {
  ssh "$REMOTE_HOST" '
    if [ -f /tmp/minos-remote-vm.pid ]; then
      pid=$(cat /tmp/minos-remote-vm.pid)
      if kill -0 "$pid" 2>/dev/null; then
        kill "$pid" 2>/dev/null || true
        for _ in 1 2 3 4 5; do
          kill -0 "$pid" 2>/dev/null || break
          sleep 0.5
        done
        kill -9 "$pid" 2>/dev/null || true
      fi
      rm -f /tmp/minos-remote-vm.pid
      echo "Stopped remote MinOS VM (pid $pid)."
    else
      echo "No remote MinOS VM PID file found."
    fi
  '
}

if [ "$ACTION" = "stop" ]; then
  stop_remote_vm
  exit 0
fi

if [ "$ACTION" = "status" ]; then
  ssh "$REMOTE_HOST" '
    if [ -f /tmp/minos-remote-vm.pid ] && kill -0 "$(cat /tmp/minos-remote-vm.pid)" 2>/dev/null; then
      echo "Remote MinOS VM is RUNNING (pid $(cat /tmp/minos-remote-vm.pid))"
    else
      echo "Remote MinOS VM is STOPPED"
    fi
    if [ -f /tmp/minos-remote-vm.log ]; then
      echo "--- serial log (last 20 lines) ---"
      tail -n 20 /tmp/minos-remote-vm.log
    fi
  '
  exit 0
fi

if [ "$ACTION" = "restart" ]; then
  stop_remote_vm
fi

echo "Ensuring x86_64 KVM MinOS VM is running on $REMOTE_HOST (${CPUS} vCPUs, ${MEM} MiB RAM, ${XRES}x${YRES})..."
ssh "$REMOTE_HOST" bash -s -- "$REMOTE_OUT" "$REMOTE_VNC_DISPLAY" "$XRES" "$YRES" "$CPUS" "$MEM" "$VNC_PASSWORD" <<'EOF'
set -euo pipefail
OUT="$1"
VNC_DISP="$2"
XRES="$3"
YRES="$4"
CPUS="$5"
MEM="$6"
VNC_PASS="$7"

if [ -f /tmp/minos-remote-vm.pid ] && kill -0 "$(cat /tmp/minos-remote-vm.pid)" 2>/dev/null; then
  echo "Reusing running MinOS KVM VM (pid $(cat /tmp/minos-remote-vm.pid))."
  exit 0
fi

for f in kernel initrd cmdline disk.img; do
  if [ ! -e "$OUT/$f" ]; then
    echo "Missing $OUT/$f — run /home/carlo/minos-build-x86_64.sh first." >&2
    exit 1
  fi
done

CMDLINE="$(cat "$OUT/cmdline") console=ttyS0"
rm -f /tmp/minos-remote-vm.log /tmp/minos-remote-vm.mon

nohup qemu-system-x86_64 \
  -enable-kvm \
  -machine q35 \
  -cpu host \
  -smp "$CPUS" \
  -m "$MEM" \
  -kernel "$OUT/kernel" \
  -initrd "$OUT/initrd" \
  -append "$CMDLINE" \
  -drive "file=$OUT/disk.img,if=virtio,format=raw,readonly=on" \
  -netdev user,id=net0 \
  -device virtio-net-pci,netdev=net0 \
  -device "virtio-gpu-pci,xres=${XRES},yres=${YRES}" \
  -device qemu-xhci \
  -device usb-kbd \
  -device usb-tablet \
  -vnc "127.0.0.1:${VNC_DISP},password=on" \
  -serial "file:/tmp/minos-remote-vm.log" \
  -monitor "unix:/tmp/minos-remote-vm.mon,server,nowait" \
  </dev/null >/tmp/minos-remote-vm.stderr 2>&1 &

VM_PID=$!
echo "$VM_PID" > /tmp/minos-remote-vm.pid
sleep 1
if ! kill -0 "$VM_PID" 2>/dev/null; then
  echo "QEMU failed to start:" >&2
  cat /tmp/minos-remote-vm.stderr >&2
  exit 1
fi

# Configure VNC password (macOS Screen Sharing requires VNC Auth SecurityType=2).
python3 - "$VNC_PASS" <<'PY'
import socket, sys, time
pw = sys.argv[1]
for _ in range(20):
    try:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.connect("/tmp/minos-remote-vm.mon")
        s.settimeout(1.0)
        try:
            s.recv(4096)
        except Exception:
            pass
        s.sendall(f"set_password vnc {pw}\n".encode())
        time.sleep(0.2)
        try:
            s.recv(4096)
        except Exception:
            pass
        s.close()
        break
    except Exception:
        time.sleep(0.2)
PY

echo "Started MinOS KVM VM (pid $VM_PID) on 127.0.0.1:$((5900 + VNC_DISP)) (VNC password: ${VNC_PASS})."
EOF

echo "Opening SSH VNC tunnel: 127.0.0.1:${LOCAL_VNC_PORT} -> ${REMOTE_HOST}:127.0.0.1:${REMOTE_VNC_PORT}"
echo "VNC password: ${VNC_PASSWORD} | MinOS login: minos / minos"
echo "(Ctrl-C here closes the tunnel; VM keeps running. Use --stop to shut it down.)"

if command -v open >/dev/null 2>&1; then
  (sleep 1 && open "vnc://:${VNC_PASSWORD}@127.0.0.1:${LOCAL_VNC_PORT}") &
fi

exec ssh -N -o ExitOnForwardFailure=yes -L "127.0.0.1:${LOCAL_VNC_PORT}:127.0.0.1:${REMOTE_VNC_PORT}" "$REMOTE_HOST"
