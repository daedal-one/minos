# First things a MinOS user's COSMIC session needs. Run at every login; see nixos/modules/cosmic.nix
# and nixos/tests/login-scripts.sh.
set -eu

config="$HOME/.config"
applet='"com.minos.CosmicAppletUxp"'
notifications='"com.system76.CosmicAppletNotifications"'

# Only when missing: `install -d` would also reset the mode the user chose.
[ -d "$config" ] || install -d -m 0700 "$config"
install -d -m 0700 "$config/minos"

[ -e "$config/cosmic-initial-setup-done" ] || : > "$config/cosmic-initial-setup-done"

# Put the UXP applet on a panel the user already customised, once: afterwards it may be removed.
marker="$config/minos/uxp-applet-panel-v1"
wings="$config/cosmic/com.system76.CosmicPanel.Panel/v1/plugins_wings"
[ ! -e "$marker" ] || exit 0
if [ -f "$wings" ] && [ ! -L "$wings" ] && ! grep -qF "$applet" "$wings"; then
  new="$wings.minos-new"
  if grep -qF "$notifications" "$wings"; then
    sed "s|$notifications|$applet, $notifications|" "$wings" > "$new"
  else
    # `Some(([left], [right]))`: first in the right-hand list, so that it does not matter whether
    # that list is empty or ends with a comma.
    sed "s|\], *\[|], [$applet, |" "$wings" > "$new"
  fi
  if grep -qF "$applet" "$new"; then
    cat "$new" > "$wings"
  else
    echo "minos-cosmic-user-init: unknown panel layout, UXP applet not added" >&2
  fi
  rm -f "$new"
fi
: > "$marker"
