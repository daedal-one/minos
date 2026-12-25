# Move what first-boot setup left for this user into the encrypted home, then wipe it.
# usage: firstboot-seed-import.sh keyd|plain <seed-dir>; see nixos/modules/uxp-desktop.nix and
# nixos/tests/login-scripts.sh.
set -eu

mode=$1
seed_dir=$2
key_socket=${UXP_KEY_SOCKET:-/run/uxp-key/key.sock}
max_failed_logins=3

if [ ! -d "$seed_dir" ] || [ -L "$seed_dir" ]; then
  exit 0
fi
install -d -m 0700 "$HOME/.config/uxp" "$HOME/.config/minos"

is_file() { [ -f "$1" ] && [ ! -L "$1" ]; }
import() {
  if is_file "$seed_dir/$1" && [ ! -e "$2" ]; then
    install -m 0600 "$seed_dir/$1" "$2"
  fi
}

import uxp-identity.json "$HOME/.config/minos/uxp-identity.json"
import agent.json "$HOME/.config/minos/agent.json"

keep=
state="$seed_dir/agent-state.json"
if [ "$mode" = plain ]; then
  import agent-state.json "$HOME/.config/uxp/agent-state.json"
elif is_file "$state"; then
  # Must run before uxp-key-login.service, which makes a random device key if there is none.
  tries=0
  while [ ! -S "$key_socket" ] && [ "$tries" -lt 25 ]; do
    sleep 0.2
    tries=$((tries + 1))
  done
  if ! uxp-keyd adopt-firstboot "$state" --strip-out "$HOME/.config/uxp/firstboot-adopt.json"; then
    failed="$seed_dir/adopt-failures"
    count=$(($(cat "$failed" 2>/dev/null || echo 0) + 1))
    if [ "$count" -lt "$max_failed_logins" ]; then
      # The only copy of the paired identity: keep it, and uxp-key-login waits for the next login.
      echo "$count" > "$failed"
      keep=1
      echo "firstboot-seed-import: adoption failed ($count of $max_failed_logins); kept for the next login" >&2
    else
      # Go on without it rather than have no keys for good, but still do not destroy it.
      install -m 0600 "$state" "$HOME/.config/uxp/firstboot-state.failed.json"
      echo "firstboot-seed-import: adoption failed $count times; state moved to ~/.config/uxp/firstboot-state.failed.json, pair this device again" >&2
    fi
  fi
fi

# Overwrite what is left before unlinking it. The directory itself stays: its parent is root's.
if [ -n "$keep" ]; then
  find "$seed_dir" -mindepth 1 -type f ! -name agent-state.json ! -name adopt-failures \
    -exec shred -u {} + 2>/dev/null || true
  exit 1
fi
find "$seed_dir" -mindepth 1 -type f -exec shred -u {} + 2>/dev/null || true
find "$seed_dir" -mindepth 1 -delete
