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

MINOS_REPO="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
VM_DIR="${MINOS_VM_DIR:-$MINOS_REPO/.vm}"
REMOTE_HOST="${MINOS_REMOTE_HOST:-carlo@dsh-dev}"
REMOTE_OUT="${MINOS_REMOTE_OUT:-/home/carlo/minos-out-x86_64}"
LOCAL_VNC_PORT="${MINOS_VNC_PORT:-5901}"
REMOTE_VNC_DISPLAY="${MINOS_REMOTE_VNC_DISPLAY:-1}"
REMOTE_VNC_PORT=$((5900 + REMOTE_VNC_DISPLAY))
LOCAL_SPICE_PORT="${MINOS_SPICE_PORT:-5930}"
REMOTE_SPICE_PORT="${MINOS_REMOTE_SPICE_PORT:-5930}"
VNC_PASSWORD="${MINOS_VNC_PASSWORD:-minos}"
CLIENT="${MINOS_REMOTE_CLIENT:-auto}" # auto | spice | vnc | none
CLIPBOARD="${MINOS_CLIPBOARD:-1}"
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

# UXP clipboard bridge (ipc/clip/current): run the local macOS uxp-clipd host peer on
# 127.0.0.1:7390, sync its session token to dsh-dev for QEMU fw_cfg, and reverse-forward
# dsh-dev:127.0.0.1:7390 -> macOS:127.0.0.1:7390 so guest 10.0.2.2:7390 reaches macOS.
CLIPD_PID=""
CLIP_TUNNEL_ARGS=()
REMOTE_CLIP_TOKEN=""
REMOTE_PAIRING_PEERS=""
PAIRING_PEER_IP=""
if command -v tailscale >/dev/null 2>&1; then
  PAIRING_PEER_IP="$(tailscale ip -4 2>/dev/null | head -n1 || true)"
elif [ -x /Applications/Tailscale.app/Contents/MacOS/Tailscale ]; then
  PAIRING_PEER_IP="$(/Applications/Tailscale.app/Contents/MacOS/Tailscale ip -4 2>/dev/null | head -n1 || true)"
elif command -v ifconfig >/dev/null 2>&1; then
  PAIRING_PEER_IP="$(ifconfig 2>/dev/null | awk '/inet 100\./ {print $2; exit}')"
fi
if [ -n "$PAIRING_PEER_IP" ]; then
  REMOTE_PAIRING_PEERS="/tmp/minos-remote-vm.pairing-peers"
  printf '%s:7445\n' "$PAIRING_PEER_IP" | ssh "$REMOTE_HOST" "cat > '$REMOTE_PAIRING_PEERS'"
fi
if [ "$CLIPBOARD" = "1" ]; then
  mkdir -p "$VM_DIR"
  CLIPD="${UXP_CLIPD:-$VM_DIR/tools/bin/uxp-clipd}"
  if [ ! -x "$CLIPD" ]; then
    echo "Building the macOS uxp-clipd host peer..."
    cargo install --quiet --locked --path "$MINOS_REPO/crates/uxp-clipd" --root "$VM_DIR/tools"
  fi
  TOKEN_FILE="$("$CLIPD" token)"
  if nc -z 127.0.0.1 7390 2>/dev/null; then
    echo "uxp-clipd host peer already listening on 127.0.0.1:7390; reusing it."
  else
    mkdir -p "$VM_DIR/uxp"
    "$CLIPD" host --uxp-root "$VM_DIR/uxp" 2>>"$VM_DIR/uxp-clipd.log" &
    CLIPD_PID=$!
    echo "uxp-clipd host peer started (pid $CLIPD_PID, log $VM_DIR/uxp-clipd.log)."
  fi
  REMOTE_CLIP_TOKEN="/tmp/minos-remote-vm.clip-token"
  ssh "$REMOTE_HOST" "umask 077 && cat > '$REMOTE_CLIP_TOKEN'" < "$TOKEN_FILE"
  CLIP_TUNNEL_ARGS=(-R "127.0.0.1:7390:127.0.0.1:7390")
fi
cleanup() { [ -n "$CLIPD_PID" ] && kill "$CLIPD_PID" 2>/dev/null || true; }
trap cleanup EXIT INT TERM

echo "Ensuring x86_64 KVM MinOS VM is running on $REMOTE_HOST (${CPUS} vCPUs, ${MEM} MiB RAM, ${XRES}x${YRES})..."
ssh "$REMOTE_HOST" bash -s -- "$REMOTE_OUT" "$REMOTE_VNC_DISPLAY" "$REMOTE_SPICE_PORT" "$XRES" "$YRES" "$CPUS" "$MEM" "$VNC_PASSWORD" "$REMOTE_CLIP_TOKEN" "$REMOTE_PAIRING_PEERS" <<'EOF'
set -euo pipefail
OUT="$1"
VNC_DISP="$2"
SPICE_PORT="$3"
XRES="$4"
YRES="$5"
CPUS="$6"
MEM="$7"
VNC_PASS="$8"
CLIP_TOKEN="$9"
PAIRING_PEERS="${10:-}"

if [ -f /tmp/minos-remote-vm.pid ] && kill -0 "$(cat /tmp/minos-remote-vm.pid)" 2>/dev/null; then
  echo "Reusing running MinOS KVM VM (pid $(cat /tmp/minos-remote-vm.pid))."
  if [ -S /tmp/minos-remote-vm.mon ]; then
    python3 - <<'PY'
import socket, time
try:
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect("/tmp/minos-remote-vm.mon")
    s.settimeout(0.8)
    try: s.recv(4096)
    except Exception: pass
    s.sendall(b"info status\n")
    time.sleep(0.2)
    out = b""
    try:
        while True:
            chunk = s.recv(4096)
            if not chunk: break
            out += chunk
    except Exception: pass
    status = out.decode(errors="replace").lower()
    if "suspended" in status:
        s.sendall(b"system_wakeup\n")
        time.sleep(0.3)
        print("Woke suspended MinOS VM.")
    elif "paused" in status:
        s.sendall(b"cont\n")
        time.sleep(0.2)
        print("Resumed paused MinOS VM.")
    s.close()
except Exception:
    pass
PY
  fi
  exit 0
fi

for f in kernel initrd cmdline disk.img; do
  if [ ! -e "$OUT/$f" ]; then
    echo "Missing $OUT/$f — run /home/carlo/minos-build-x86_64.sh first." >&2
    exit 1
  fi
done

CMDLINE="$(cat "$OUT/cmdline") console=ttyS0"
rm -f /tmp/minos-remote-vm.log /tmp/minos-remote-vm.mon /tmp/minos-remote-vm.serial

CLIP_FW_CFG=()
if [ -n "$CLIP_TOKEN" ] && [ -f "$CLIP_TOKEN" ]; then
  CLIP_FW_CFG=(-fw_cfg "name=opt/minos/uxp-clip-token,file=${CLIP_TOKEN}")
fi
if [ -n "$PAIRING_PEERS" ] && [ -f "$PAIRING_PEERS" ]; then
  CLIP_FW_CFG+=(-fw_cfg "name=opt/minos/uxp-pairing-peers,file=${PAIRING_PEERS}")
fi

UXP_FWD_IP="$(tailscale ip -4 2>/dev/null | head -n1 || true)"
if [ -z "$UXP_FWD_IP" ]; then
  UXP_FWD_IP="127.0.0.1"
fi

nohup qemu-system-x86_64 \
  -enable-kvm \
  -machine q35,vmport=off \
  -global ICH9-LPC.disable_s3=1 \
  -global ICH9-LPC.disable_s4=1 \
  -cpu host \
  -smp "$CPUS" \
  -m "$MEM" \
  -kernel "$OUT/kernel" \
  -initrd "$OUT/initrd" \
  -append "$CMDLINE" \
  -drive "file=$OUT/disk.img,if=virtio,format=raw,readonly=on" \
  -netdev "user,id=net0,hostfwd=udp:${UXP_FWD_IP}:7444-:7443,hostfwd=udp:${UXP_FWD_IP}:7445-:7445" \
  -device virtio-net-pci,netdev=net0 \
  -vga none \
  -device "virtio-gpu-pci,xres=${XRES},yres=${YRES}" \
  -device qemu-xhci \
  -device usb-kbd \
  -device usb-tablet \
  "${CLIP_FW_CFG[@]}" \
  -device virtio-serial-pci \
  -chardev spicevmc,id=vdagent,name=vdagent \
  -device virtserialport,chardev=vdagent,name=com.redhat.spice.0 \
  -audiodev spice,id=snd0 \
  -device ich9-intel-hda \
  -device hda-output,audiodev=snd0 \
  -spice "addr=127.0.0.1,port=${SPICE_PORT},disable-ticketing=on" \
  -vnc "127.0.0.1:${VNC_DISP},password=on" \
  -chardev "socket,id=ser0,path=/tmp/minos-remote-vm.serial,server=on,wait=off,logfile=/tmp/minos-remote-vm.log" \
  -serial "chardev:ser0" \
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

echo "Started MinOS KVM VM (pid $VM_PID): SPICE 127.0.0.1:${SPICE_PORT}, VNC 127.0.0.1:$((5900 + VNC_DISP)) (password: ${VNC_PASS})."
EOF

echo "Opening SSH tunnels:"
echo "  SPICE:     spice://127.0.0.1:${LOCAL_SPICE_PORT} -> ${REMOTE_HOST}:127.0.0.1:${REMOTE_SPICE_PORT}"
echo "  VNC:       127.0.0.1:${LOCAL_VNC_PORT} -> ${REMOTE_HOST}:127.0.0.1:${REMOTE_VNC_PORT} (password: ${VNC_PASSWORD})"
if [ "$CLIPBOARD" = "1" ]; then
  echo "  Clipboard: UXP ipc/clip/current (${REMOTE_HOST}:127.0.0.1:7390 -> macOS:127.0.0.1:7390)"
fi
echo "MinOS login: minos / minos  (Ctrl-C closes tunnels; VM keeps running. Use --stop to shut it down.)"

launch_client() {
  sleep 1
  if [ "$CLIENT" = "none" ]; then
    return
  fi
  if [ "$CLIENT" = "spice" ] || { [ "$CLIENT" = "auto" ] && command -v remote-viewer >/dev/null 2>&1; }; then
    remote-viewer "spice://127.0.0.1:${LOCAL_SPICE_PORT}" >/dev/null 2>&1 &
    return
  fi
  if command -v vncviewer >/dev/null 2>&1; then
    vncviewer "127.0.0.1:${LOCAL_VNC_PORT}" >/dev/null 2>&1 &
    return
  fi
  for app in "/Applications/TigerVNC Viewer"*.app; do
    if [ -d "$app" ]; then
      open -a "$app" --args "127.0.0.1:${LOCAL_VNC_PORT}" >/dev/null 2>&1 &
      return
    fi
  done
  if command -v open >/dev/null 2>&1; then
    open "vnc://:${VNC_PASSWORD}@127.0.0.1:${LOCAL_VNC_PORT}"
  fi
}

launch_client &

exec ssh -N -o ExitOnForwardFailure=yes \
  -L "127.0.0.1:${LOCAL_SPICE_PORT}:127.0.0.1:${REMOTE_SPICE_PORT}" \
  -L "127.0.0.1:${LOCAL_VNC_PORT}:127.0.0.1:${REMOTE_VNC_PORT}" \
  "${CLIP_TUNNEL_ARGS[@]}" \
  "$REMOTE_HOST"
