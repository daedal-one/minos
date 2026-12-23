# Run one program of a sandboxed app: minos-sandbox CONFIG ARGS...
# CONFIG is written by sandbox-app/default.nix. See docs/system-architecture.md, "App sandbox".

# shellcheck source=/dev/null
source "$1"
shift

# An agent's sandbox (crates/minos-sandbox) is stricter than this one and allows none inside it.
if [[ $mode == cli && -d /run/minos-sandbox ]]; then exec "$exe" "$@"; fi

: "${XDG_RUNTIME_DIR:?no user session}"
home=$HOME
instance=minos-$$
data=${XDG_DATA_HOME:-$home/.local/share}/minos-apps/$app_id
run=$XDG_RUNTIME_DIR/minos-apps/$app_id
info=$XDG_RUNTIME_DIR/.flatpak/$instance
staging=
mkdir -p "$data" "$run" "$info"
trap 'rm -rf "$info" "$run/wayland-$$" "$run/bus-$$" ${staging:+"$staging"}' EXIT

# What xdg-desktop-portal and the document portal read to recognise a sandboxed app.
shared=
if [[ $network == 1 ]]; then shared='network;'; fi
printf '[Application]\nname=%s\n\n[Instance]\ninstance-id=%s\n\n[Context]\nshared=%s\n' \
  "$app_id" "$instance" "$shared" >"$info/info"

# Paths that are never handed to an app, whatever the command line says.
shareable() {
  case $1 in
    /nix | /nix/* | /proc | /proc/* | /dev | /dev/* | /sys | /sys/* | /etc | /etc/*) return 1 ;;
    /run/media/*) ;;
    / | /run | /run/*) return 1 ;;
    "$home"/.ssh | "$home"/.ssh/* | "$home"/.local/share/minos-apps | "$home"/.local/share/minos-apps/*) return 1 ;;
  esac
}
# A whole directory is more: not the home directory or above it, its dot directories, or /uxp.
shareable_dir() {
  shareable "$1" || return 1
  case $1 in
    /uxp | "$home"/.*) return 1 ;;
  esac
  [[ $home/ != "$1"/* ]]
}

visible() {
  local dir
  for dir in "${home_dirs[@]}"; do
    [[ $1 == "$home/$dir"/* ]] && return 0
  done
  return 1
}

args=()
mounts=()
outputs=()
declare -A stage=()

if [[ $mode == gui ]]; then
  # Files named on the command line (double click, "open with") go through the document portal,
  # which gives this app, and no other, access to exactly that file.
  for arg in "$@"; do
    path=$arg
    case $arg in
      file://*)
        path=${arg#file://}
        path=${path//+/\\x2b}
        printf -v path '%b' "${path//%/\\x}"
        ;;
      -* | *://*) path= ;;
    esac
    if [[ -n $path && -f $path ]]; then
      path=$(realpath -- "$path")
      if visible "$path"; then
        arg=$path
      elif shareable "$path" &&
        exported=$(flatpak document-export --app="$app_id" --allow-read --allow-write "$path"); then
        arg=$exported
      else
        echo "minos-sandbox: $path is not available to $app_id" >&2
      fi
    fi
    args+=("$arg")
  done
else
  # A command-line run sees the files it names and nothing else: existing files are copied into
  # private directories mounted at the same paths, and only the named paths are copied back.
  previous=
  declare -A dirs=()
  for arg in "$@"; do
    value=$arg
    if [[ $arg == *=* ]]; then value=${arg#*=}; fi
    option=$previous
    previous=$arg
    [[ -z $value || $value == -* || $value == *://* ]] && continue
    [[ -e $value || $value == */* || $value == *.* || $option == --out* ]] || continue
    path=$(realpath -m -- "$value") || continue
    if [[ -d $path ]]; then
      if shareable_dir "$path"; then dirs[$path]=1; fi
    elif shareable "$path" && [[ -d ${path%/*} ]]; then
      parent=${path%/*}
      if [[ -z ${stage[$parent]:-} ]]; then
        staging=${staging:-$(mktemp -d "$run/files.XXXXXX")}
        stage[$parent]=$(mktemp -d "$staging/XXXXXX")
      fi
      if [[ -f $path ]]; then cp -p -- "$path" "${stage[$parent]}/${path##*/}"; fi
      outputs+=("$path")
    fi
  done
  args=("$@")
  # Parents before children, so that no mount hides another.
  while IFS= read -r path; do
    [[ -n $path ]] || continue
    mounts+=(--bind "${stage[$path]:-$path}" "$path")
  done < <(printf '%s\n' "${!stage[@]}" "${!dirs[@]}" | sort -u)
fi

bwrap=(
  --die-with-parent --new-session
  --unshare-user-try --unshare-pid --unshare-ipc --unshare-uts --unshare-cgroup-try
  --clearenv
  --proc /proc --dev /dev
  --tmpfs /tmp --tmpfs /var/tmp
  --ro-bind /nix/store /nix/store
  --symlink "$sh" /bin/sh
  --symlink "$(readlink -f /run/current-system)" /run/current-system
  --ro-bind "$info/info" /.flatpak-info
  --perms 0700 --dir "$XDG_RUNTIME_DIR"
  --bind "$data" "$home"
  --ro-bind-try "$home/.config/user-dirs.dirs" "$home/.config/user-dirs.dirs"
  --ro-bind-try "$home/.local/share/fonts" "$home/.local/share/fonts"
)
if [[ $network != 1 ]]; then bwrap+=(--unshare-net); fi
# The app domain of nixos/modules/selinux.
if [[ -e /sys/fs/selinux/enforce ]]; then bwrap+=(--exec-label system_u:system_r:app_t); fi

etc=(fonts ssl pki passwd group nsswitch.conf zoneinfo machine-id os-release)
if [[ $network == 1 ]]; then etc+=(resolv.conf hosts host.conf); fi
if [[ $audio == 1 ]]; then etc+=(alsa asound.conf pulse pipewire); fi
for name in "${etc[@]}" "${etc_extra[@]}"; do
  bwrap+=(--ro-bind-try "/etc/$name" "/etc/$name")
done
# An app that sees /.flatpak-info looks for its system configuration under /app/etc: Firefox would
# otherwise silently run without its policies.
for name in "${etc_extra[@]}"; do bwrap+=(--ro-bind-try "/etc/$name" "/app/etc/$name"); done
for link in /etc/static /etc/localtime; do
  if [[ -L $link ]]; then bwrap+=(--symlink "$(readlink "$link")" "$link"); fi
done
for path in "${ro_paths[@]}"; do bwrap+=(--ro-bind-try "$path" "$path"); done
if [[ $network == 1 ]]; then bwrap+=(--ro-bind-try /run/nscd /run/nscd); fi

if [[ -e /run/opengl-driver ]]; then
  bwrap+=(--symlink "$(readlink -f /run/opengl-driver)" /run/opengl-driver)
fi
bwrap+=(--dev-bind-try /dev/dri /dev/dri)
for path in /dev/nvidia*; do
  if [[ -e $path ]]; then bwrap+=(--dev-bind "$path" "$path"); fi
done
for name in block bus class dev devices; do
  bwrap+=(--ro-bind-try "/sys/$name" "/sys/$name")
done
# Security keys (WebAuthn). udev only gives the user the hidraw nodes of keys and game pads; a key
# plugged in after the app started is not visible to it.
if [[ $hidraw == 1 ]]; then
  bwrap+=(--ro-bind-try /run/udev /run/udev)
  for path in /dev/hidraw*; do
    if [[ -e $path ]]; then bwrap+=(--dev-bind "$path" "$path"); fi
  done
fi

for dir in "${home_dirs[@]}"; do
  mkdir -p "$home/$dir"
  bwrap+=(--bind "$home/$dir" "$home/$dir")
done

for name in HOME USER LOGNAME XDG_RUNTIME_DIR LANG LANGUAGE "${!LC_@}" TZ TZDIR LOCALE_ARCHIVE \
  XDG_CURRENT_DESKTOP XDG_SESSION_DESKTOP XDG_SESSION_TYPE XDG_DATA_DIRS XCURSOR_THEME XCURSOR_SIZE \
  XCURSOR_PATH "${env_pass[@]}"; do
  if [[ -v $name ]]; then bwrap+=(--setenv "$name" "${!name}"); fi
done
bwrap+=(--setenv PATH /run/current-system/sw/bin)

if [[ $audio == 1 ]]; then
  bwrap+=(--ro-bind-try "$XDG_RUNTIME_DIR/pulse/native" "$XDG_RUNTIME_DIR/pulse/native")
fi

command=(bwrap)
if [[ $mode == gui ]]; then
  # The proxy runs in its own bwrap because the portal identifies the caller by the /.flatpak-info
  # of the process on the other end of the bus connection, which is the proxy. It exits once
  # nothing holds the read end of {sync}: this script and the sandbox.
  exec {sync}< <(exec bwrap --ro-bind /nix/store /nix/store \
    --bind "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR" --ro-bind "$info/info" /.flatpak-info -- \
    xdg-dbus-proxy --fd=1 "${DBUS_SESSION_BUS_ADDRESS:?no session bus}" "$run/bus-$$" \
    --filter "${dbus[@]}")
  if ! read -r -N1 -u "$sync"; then
    echo "minos-sandbox: the D-Bus proxy did not start" >&2
    exit 1
  fi
  bwrap+=(--sync-fd "$sync"
    --bind "$run/bus-$$" "$XDG_RUNTIME_DIR/bus"
    --setenv DBUS_SESSION_BUS_ADDRESS "unix:path=$XDG_RUNTIME_DIR/bus")

  # Starts the document portal, so that its mount exists.
  if busctl --user call org.freedesktop.portal.Documents /org/freedesktop/portal/documents \
    org.freedesktop.portal.Documents GetMountPoint >/dev/null; then
    bwrap+=(--bind "$XDG_RUNTIME_DIR/doc/by-app/$app_id" "$XDG_RUNTIME_DIR/doc")
  fi

  bwrap+=(--ro-bind "$run/wayland-$$" "$XDG_RUNTIME_DIR/wayland-0" --setenv WAYLAND_DISPLAY wayland-0)
  command=(minos-wl-context "$run/wayland-$$" "$app_id" "$instance" bwrap)

  # A live-control server inside the sandbox's own network namespace, reachable on the same
  # loopback port outside: each connection enters the namespace, so nothing the app controls on
  # the file system is involved.
  if [[ -n $control_port && $network != 1 ]]; then
    token=$XDG_RUNTIME_DIR/minos-hud/$control_name.token
    if [[ -f $token ]]; then
      upper=${control_name^^}
      bwrap+=(--ro-bind "$token" "$token"
        --setenv "${upper}_CONTROL_PORT" "$control_port"
        --setenv "${upper}_CONTROL_TOKEN_FILE" "$token")
      socat "TCP-LISTEN:$control_port,bind=127.0.0.1,reuseaddr,fork" \
        "EXEC:$forward $info/bwrapinfo.json $control_port" &
      trap 'kill "$!" 2>/dev/null || true; rm -rf "$info" "$run/wayland-$$" "$run/bus-$$"' EXIT
    fi
  fi
fi

bwrap+=("${mounts[@]}")
if [[ -d $PWD ]]; then bwrap+=(--dir "$PWD" --chdir "$PWD"); fi

status=0
"${command[@]}" "${bwrap[@]}" --info-fd 9 -- "$exe" "${args[@]}" 9>"$info/bwrapinfo.json" || status=$?

# The app controls what is in the staging directories: copy back only the paths that were named,
# never following or creating a link.
for path in "${outputs[@]}"; do
  staged=${stage[${path%/*}]}/${path##*/}
  [[ -L $staged ]] && continue
  if [[ -f $staged ]]; then
    cmp -s -- "$staged" "$path" || cp --remove-destination -- "$staged" "$path"
  elif [[ -d $staged && ! -e $path ]]; then
    find "$staged" ! -type f ! -type d -delete
    cp -rT -- "$staged" "$path"
  fi
done
exit "$status"
