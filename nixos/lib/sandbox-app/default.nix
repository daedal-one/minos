# Wraps a desktop app in bubblewrap. The result carries the app's programs, desktop entries, icons
# and MIME types under their usual names, so installing it instead of the app covers every way of
# starting it. The app's own files are only reachable from inside the sandbox.
# See docs/system-architecture.md, "App sandbox".
{ pkgs }:
let
  inherit (pkgs) lib;

  wlContext =
    pkgs.runCommandCC "minos-wl-context"
      {
        nativeBuildInputs = [
          pkgs.pkg-config
          pkgs.wayland-scanner
        ];
        buildInputs = [ pkgs.wayland ];
        meta.mainProgram = "minos-wl-context";
      }
      ''
        xml=${pkgs.wayland-protocols}/share/wayland-protocols/staging/security-context/security-context-v1.xml
        wayland-scanner client-header "$xml" security-context-v1.h
        wayland-scanner private-code "$xml" protocol.c
        mkdir -p $out/bin
        $CC -O2 -Wall -Werror -Wno-unused-parameter -I. ${./wl-context.c} protocol.c \
          $(pkg-config --cflags --libs wayland-client) -o $out/bin/minos-wl-context
      '';

  # One connection to a live-control port inside the sandbox's network namespace.
  forward = pkgs.writeShellScript "minos-sandbox-forward" ''
    pid=$(${lib.getExe pkgs.gnused} -n 's/.*"child-pid": *\([0-9]*\).*/\1/p' "$1")
    exec ${pkgs.util-linux}/bin/nsenter -U -n --preserve-credentials -t "$pid" \
      ${lib.getExe pkgs.socat} - "TCP:127.0.0.1:$2"
  '';

  launcher = pkgs.writeShellApplication {
    name = "minos-sandbox";
    runtimeInputs = [
      pkgs.bubblewrap
      pkgs.coreutils
      pkgs.diffutils
      pkgs.findutils
      pkgs.flatpak
      pkgs.socat
      pkgs.systemd
      pkgs.xdg-dbus-proxy
      wlContext
    ];
    # Arrays and settings come from the sourced config file.
    excludeShellChecks = [ "SC2154" ];
    text = builtins.readFile ./launch.sh;
  };
in
{
  package,
  # Reverse-DNS name: the app's identity for portals and the compositor, and its data directory.
  appId,
  # Program names under bin/ that open windows, and those that only work on files.
  gui,
  cli ? [ ],
  network ? false,
  audio ? false,
  # Security keys through /dev/hidraw*.
  hidraw ? false,
  # Directories below $HOME shared read-write with the real home.
  homeDirs ? [ ],
  readOnlyPaths ? [ ],
  etc ? [ ],
  passEnv ? [ ],
  # Extra xdg-dbus-proxy rules. Portals and notifications are always allowed.
  dbus ? [ ],
  # `{ name, port }` of an ArtCraft live-control server that uxp-mcp-bridge connects to.
  control ? null,
}:
let
  config =
    mode: program:
    pkgs.writeText "${program}-sandbox.sh" (
      lib.toShellVars {
        app_id = appId;
        exe = "${package}/bin/${program}";
        sh = "${pkgs.bash}/bin/sh";
        inherit mode forward;
        network = mode == "gui" && network;
        audio = mode == "gui" && audio;
        hidraw = mode == "gui" && hidraw;
        home_dirs = lib.optionals (mode == "gui") homeDirs;
        ro_paths = readOnlyPaths;
        etc_extra = etc;
        env_pass = passEnv;
        dbus = [
          "--talk=org.freedesktop.portal.Desktop"
          "--talk=org.freedesktop.portal.Documents"
          "--talk=org.freedesktop.Notifications"
          "--own=${appId}"
          "--own=${appId}.*"
        ]
        ++ dbus;
        control_name = if control == null then "" else control.name;
        control_port = if control == null then "" else toString control.port;
      }
    );

  shim = mode: program: ''
    printf '#!%s\nexec %s %s "$@"\n' ${pkgs.runtimeShell} ${lib.getExe launcher} ${config mode program} \
      > $out/bin/${program}
    chmod +x $out/bin/${program}
  '';
in
pkgs.runCommand "${package.pname or (lib.getName package)}-sandboxed-${lib.getVersion package}"
  {
    pname = package.pname or (lib.getName package);
    version = lib.getVersion package;
    passthru = {
      unsandboxed = package;
      inherit appId;
    };
    meta = (package.meta or { }) // {
      mainProgram = lib.head gui;
      outputsToInstall = [ "out" ];
    };
  }
  ''
    mkdir -p $out/bin $out/share
    ${lib.concatMapStrings (shim "gui") gui}
    ${lib.concatMapStrings (shim "cli") cli}

    # Not share/dbus-1 or share/systemd: activation files would start the app unsandboxed.
    for dir in icons mime metainfo pixmaps doc man; do
      if [ -e ${package}/share/$dir ]; then
        ln -s ${package}/share/$dir $out/share/$dir
      fi
    done
    if [ -d ${package}/share/applications ]; then
      mkdir $out/share/applications
      for file in ${package}/share/applications/*.desktop; do
        sed -e "s|${package}/bin/|$out/bin/|g" -e '/^DBusActivatable=/d' "$file" \
          > "$out/share/applications/$(basename "$file")"
      done
      if grep -rF ${package} $out/share/applications; then
        echo "a desktop entry still starts the unsandboxed app" >&2
        exit 1
      fi
    fi
  ''
