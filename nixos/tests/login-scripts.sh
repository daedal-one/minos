#!/usr/bin/env bash
# Tests of the login scripts in nixos/lib with a stand-in uxp-keyd: bash nixos/tests/login-scripts.sh
set -euo pipefail
lib="$(cd "$(dirname "$0")/../lib" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }
mode_of() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }

# ---- cosmic-user-init.sh
init() { HOME="$1" bash "$lib/cosmic-user-init.sh"; }
# The panel layout after one login, without white space.
panel() {
  local home="$tmp/$1" wings
  wings="$home/.config/cosmic/com.system76.CosmicPanel.Panel/v1/plugins_wings"
  mkdir -p "$(dirname "$wings")"
  printf '%s' "$2" > "$wings"
  init "$home"
  tr -d ' \n' < "$wings"
}
uxp='"com.minos.CosmicAppletUxp"'
notif='"com.system76.CosmicAppletNotifications"'
[ "$(panel pretty $'Some(([\n    "a",\n], [\n    "b",\n]))')" = "Some(([\"a\",],[$uxp,\"b\",]))" ] || fail "trailing comma"
[ "$(panel empty 'Some((["a"], []))')" = "Some(([\"a\"],[$uxp,]))" ] || fail "empty list"
[ "$(panel notif "Some(([\"a\"], [$notif]))")" = "Some(([\"a\"],[$uxp,$notif]))" ] || fail "next to notifications"
[ "$(panel none None 2>/dev/null)" = None ] || fail "unknown layout changed"

mkdir -p "$tmp/h1/.config"
chmod 0750 "$tmp/h1/.config"
init "$tmp/h1"
init "$tmp/h1"
[ "$(mode_of "$tmp/h1/.config")" = 750 ] || fail ".config mode was reset"
mkdir "$tmp/h2"
init "$tmp/h2"
[ "$(mode_of "$tmp/h2/.config")" = 700 ] || fail "new .config is not private"

# ---- firstboot-seed-import.sh
mkdir "$tmp/bin"
cat > "$tmp/bin/uxp-keyd" <<'SH'
#!/bin/sh
[ -e "$ADOPT_OK" ] || exit 1
echo '{}' > "$4"
rm "$2"
SH
printf '#!/bin/sh\n' > "$tmp/bin/sleep"
sed -i.bak "1s|.*|#!$(command -v bash)|" "$tmp/bin/uxp-keyd" "$tmp/bin/sleep" # no /bin/sh in a Nix build
chmod +x "$tmp/bin/uxp-keyd" "$tmp/bin/sleep"
export ADOPT_OK="$tmp/adopt-ok" UXP_KEY_SOCKET="$tmp/no-socket"
import() { HOME="$tmp/u" PATH="$tmp/bin:$PATH" bash "$lib/firstboot-seed-import.sh" "$1" "$tmp/seed" 2>/dev/null; }
seed() {
  rm -rf "$tmp/u" "$tmp/seed"
  mkdir "$tmp/u" "$tmp/seed"
  echo identity > "$tmp/seed/agent-state.json"
  echo ai > "$tmp/seed/agent.json"
}

seed
if import keyd; then fail "a failed adoption must fail the unit"; fi
[ "$(cat "$tmp/seed/agent-state.json")" = identity ] || fail "identity lost after one failure"
[ -f "$tmp/u/.config/minos/agent.json" ] || fail "AI settings not imported"
touch "$ADOPT_OK"
import keyd || fail "retry at the next login"
[ -f "$tmp/u/.config/uxp/firstboot-adopt.json" ] || fail "no state to adopt"
[ -z "$(ls -A "$tmp/seed")" ] || fail "seed directory not wiped"

rm "$ADOPT_OK"
seed
if import keyd || import keyd; then fail "the first two failures must fail the unit"; fi
import keyd || fail "third failure must let the login go on"
[ "$(cat "$tmp/u/.config/uxp/firstboot-state.failed.json")" = identity ] || fail "identity destroyed"
[ -z "$(ls -A "$tmp/seed")" ] || fail "seed directory still blocks uxp-key-login"

seed
import plain
[ "$(cat "$tmp/u/.config/uxp/agent-state.json")" = identity ] || fail "plain import"
echo "login scripts: ok"
