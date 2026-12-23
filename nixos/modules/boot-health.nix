# Automatic boot assessment for bare metal: what a new generation must do to be blessed, and the
# reboot that lets systemd-boot's boot counter fall back when it cannot. Nothing here reboots a
# boot that systemd-boot did not count, one without a blessed older generation on the ESP, or one
# past its three attempts.
#
# `setupPending` is the shell condition under which greetd runs the first-boot GUI.
{ setupPending }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.bareMetal;
  sandbox = import ../lib/sandbox.nix;
  timeout = cfg.bootHealthTimeoutSec;
  # A boot with no verdict at all is given up after this long (initrd and booted system each).
  deadline = 3 * timeout;
  greeter = lib.optionalString config.services.greetd.enable config.services.greetd.settings.default_session.user;

  # Shared by the initrd and the booted system.
  trialLib = ''
    say() {
      echo "<2>minos-boot: $*" > /dev/kmsg 2>/dev/null || echo "minos-boot: $*"
    }

    # Whether systemd-boot counted this boot; sets $gen, $attempts and $counted (its ESP path).
    counted_boot() {
      local var=/sys/firmware/efi/efivars/LoaderBootCountPath-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f
      [ -e "$var" ] || return 1
      counted=$(tail -c +5 "$var" | tr -d '\0' | tr '\\' /)
      [[ $counted =~ /minos-gen([0-9]+)\+[0-9]+(-([0-9]+))?\.efi$ ]] || return 1
      gen=''${BASH_REMATCH[1]}
      attempts=''${BASH_REMATCH[3]:-0}
    }

    # Why rebooting this counted boot would not help; prints nothing if it would.
    no_reboot_reason() {
      local esp=/boot uki reason="no blessed older generation to fall back to"
      if ! mountpoint -q /boot; then
        esp=/run/minos-esp-check
        mkdir -p "$esp"
        mount -t vfat -o ro /dev/disk/by-partlabel/MINOS-ESP "$esp" || { echo "cannot read the ESP"; return; }
      fi
      for uki in "$esp"/EFI/Linux/minos-gen*.efi; do
        if [[ ''${uki##*/} =~ ^minos-gen([0-9]+)\.efi$ ]] && ((10#''${BASH_REMATCH[1]} < 10#$gen)); then
          reason=
        fi
      done
      # A menu default can boot an exhausted entry again and again.
      ((10#$attempts <= 3)) || reason="generation $gen is out of boot attempts"
      [ -e "$esp$counted" ] || reason="generation $gen is already blessed"
      [ "$esp" = /boot ] || umount "$esp" || true
      echo "$reason"
    }

    # Keep the evidence on the state volume, outside persist/ so that no rollback moves it.
    record() { # <state mount> <verdict>
      local dir=$1/boot-failures
      mkdir -p -m 0700 "$dir" || return 0
      {
        echo "== $(date -u +%FT%TZ) generation $gen, boot attempt $attempts: $2"
        # The reasons, which a noisy boot pushes out of the excerpts below. journald takes the
        # prefix that `say` writes for the identifier.
        timeout 30 journalctl -b --no-pager -t minos-boot || true
        timeout 30 systemctl list-units --state=failed --no-legend --no-pager || true
        timeout 30 journalctl -b --no-pager -n 50 -u minos-boot-check -u greetd || true
        echo "-- journal"
        timeout 30 journalctl -b --no-pager -n 200 || true
      } >> "$dir/generation-$gen.log" || true
      sync -f "$dir" || true
    }
  '';

  # Live login sessions of people: not the greeter, nor the first-boot GUI's account.
  sessionLib = ''
    user_sessions() { # prints "<id> <type>"
      local id key value name class type state
      for id in $(timeout 20 loginctl list-sessions --no-legend | awk '{ print $1 }'); do
        name= class= type= state=
        while IFS='=' read -r key value; do
          case $key in
            Name) name=$value ;;
            Class) class=$value ;;
            Type) type=$value ;;
            State) state=$value ;;
          esac
        done < <(timeout 20 loginctl show-session "$id" -p Name -p Class -p Type -p State)
        if [[ $class == user* && $name != minos-setup && $state != closing ]]; then
          echo "$id $type"
        fi
      done
    }
  '';

  tools = [
    config.systemd.package
    pkgs.coreutils
    pkgs.util-linux
    pkgs.gawk
  ];
in
{
  options.minos.bareMetal.bootHealthTimeoutSec = lib.mkOption {
    type = lib.types.ints.positive;
    default = 300;
    internal = true;
    description = "How long a new generation may take to show a stable greeter before its boot counts as failed.";
  };

  config = lib.mkIf cfg.enable {
    # A kernel panic reboots; the initrd takes this back on boots that are not counted.
    boot.kernelParams = [ "panic=60" ];

    # Pulled in only by boot-complete.target, which systemd wants on boot-counted boots.
    systemd.services.minos-boot-check = {
      description = "Check that this MinOS generation works";
      requiredBy = [ "boot-complete.target" ];
      before = [ "boot-complete.target" ];
      after = [
        "local-fs.target"
        "greetd.service"
      ];
      path = tools;
      # A failure here rolls the generation back, so seccomp only: no mount namespace, and no
      # PrivateNetwork, which would hide the compositor's socket in /proc/net/unix.
      serviceConfig = sandbox.restrict // {
        RestrictAddressFamilies = "AF_UNIX AF_NETLINK";
        Type = "oneshot";
        RemainAfterExit = true;
        TimeoutStartSec = timeout + 180;
      };
      script = ''
        ${trialLib}
        ${sessionLib}

        fail() {
          say "health check failed: $*"
          exit 1
        }

        for mount in /run/uxp/cas /mnt/state /var/lib/uxp /var/lib/systemd/home /home; do
          mountpoint -q "$mount" || fail "$mount is not mounted"
        done
        timeout -s KILL 60 cat /run/current-system/init ${config.systemd.package}/bin/systemctl > /dev/null ||
          fail "cannot read the store"
      ''
      + lib.optionalString config.services.greetd.enable ''
        # Sets $seen to what proves the login screen works right now, or $why.
        probe() {
          seen= why="greetd is not running"
          systemctl is-active -q greetd.service || return 0
          # Someone got through the greeter into a graphical session.
          seen=$(user_sessions | awk '$2 == "wayland" || $2 == "x11" { print "session " $1; exit }')
          [ -z "$seen" ] || return 0
          local user=${greeter} uid
          if ${setupPending}; then user=minos-setup; fi
          why="no compositor of $user is listening"
          uid=$(id -u "$user") || return 0
          # The inode of its listening Wayland socket changes whenever the compositor restarts.
          seen=$(awk -v dir="/run/user/$uid/wayland-" \
            '$4 == "00010000" && index($8, dir) == 1 { print "compositor " $7; exit }' /proc/net/unix)
        }

        # Counted polls, not the clock: time spent suspended does not count against the boot.
        last= stable=0 came_up=
        for ((poll = 0; poll < ${toString (timeout / 5)}; poll++)); do
          probe
          [ -z "$seen" ] || came_up=1
          if [ -n "$seen" ] && [ "$seen" = "$last" ]; then
            stable=$((stable + 1))
          else
            stable=0 last=$seen
          fi
          if ((stable >= 6)); then
            echo "login screen stable for 30 s ($seen)"
            exit 0
          fi
          sleep 5
        done
        [ -z "$came_up" ] || why="the login screen did not stay up for 30 s; at the end: ''${seen:-$why}"
        fail "$why"
      '';
    };

    # Waits for the verdict on a counted boot and reboots a failed one. Separate from the check so
    # that any unit required by boot-complete.target, a hang or emergency mode count as well.
    systemd.services.minos-boot-guard = {
      description = "Reboot a new MinOS generation that fails its boot";
      wantedBy = [
        "sysinit.target"
        "emergency.target"
      ];
      before = [ "shutdown.target" ];
      conflicts = [ "shutdown.target" ];
      unitConfig = {
        DefaultDependencies = false;
        IgnoreOnIsolate = true;
        ConditionKernelCommandLine = "!minos.rescue=1";
      };
      path = tools;
      # The last line of defence against a generation that does not work: it mounts the ESP and
      # reboots, so only restrictions that cannot get in the way of either.
      serviceConfig = {
        NoNewPrivileges = true;
        LockPersonality = true;
        RestrictSUIDSGID = true;
        SystemCallArchitectures = "native";
      };
      script = ''
        ${trialLib}
        ${sessionLib}

        counted_boot || exit 0
        verdict="no verdict within ${toString deadline} s"
        dropped=0
        for ((poll = 0; poll < ${toString (deadline / 5)}; poll++)); do
          if systemctl is-active -q boot-complete.target; then
            exit 0
          fi
          # Its job disappears without the target becoming active when a requirement fails.
          if jobs=$(systemctl list-jobs --no-legend boot-complete.target) && [ -z "$jobs" ]; then
            dropped=$((dropped + 1))
          else
            dropped=0
          fi
          if ((dropped >= 2)) && ! systemctl is-active -q boot-complete.target; then
            verdict="boot-complete.target failed"
            break
          fi
          sleep 5
        done
        [ "$(systemctl is-system-running)" != stopping ] || exit 0

        reason=$(no_reboot_reason)
        if [ -z "$reason" ] && [ -n "$(user_sessions)" ]; then
          reason="a user is logged in; the generation stays unblessed"
        fi
        if [ -n "$reason" ]; then
          say "generation $gen failed ($verdict); not rebooting: $reason"
          record /mnt/state "$verdict; not rebooted: $reason"
          exit 0
        fi
        say "generation $gen failed ($verdict); rebooting. Log: /mnt/state/boot-failures/generation-$gen.log"
        record /mnt/state "$verdict; rebooting"
        systemctl reboot
      '';
    };

    # The same in the initrd, where emergency mode would otherwise wait at a locked console for
    # ever. A disk still waiting for its passphrase never leads to a reboot.
    boot.initrd.systemd.services = {
      minos-boot-panic = {
        description = "Do not reboot on panic unless this boot is counted";
        wantedBy = [ "sysinit.target" ];
        unitConfig.DefaultDependencies = false;
        serviceConfig.Type = "oneshot";
        script = ''
          ${trialLib}
          counted_boot || echo 0 > /proc/sys/kernel/panic
        '';
      };

      minos-boot-emergency = {
        description = "Reboot a new MinOS generation that fails in the initrd";
        wantedBy = [ "emergency.target" ];
        unitConfig = {
          DefaultDependencies = false;
          ConditionKernelCommandLine = "!minos.rescue=1";
        };
        serviceConfig.Type = "simple";
        script = ''
          ${trialLib}
          counted_boot || exit 0
          if [ -b /dev/disk/by-partlabel/MINOS-STATE ] && [ ! -e /dev/mapper/state ]; then
            say "generation $gen failed in the initrd with the disk still locked; not rebooting"
            exit 0
          fi
          reason=$(no_reboot_reason)
          if [ -n "$reason" ]; then
            say "generation $gen failed in the initrd; not rebooting: $reason"
            exit 0
          fi
          say "generation $gen failed in the initrd; rebooting"
          if mountpoint -q /sysroot/mnt/state; then
            record /sysroot/mnt/state "failed in the initrd; rebooting"
          fi
          sleep 10
          systemctl reboot --force
        '';
      };

      minos-boot-deadline = {
        description = "Reboot a new MinOS generation that hangs in the initrd";
        wantedBy = [ "initrd.target" ];
        # Past every passphrase prompt.
        after = [ "cryptsetup.target" ];
        unitConfig = {
          DefaultDependencies = false;
          ConditionKernelCommandLine = "!minos.rescue=1";
        };
        serviceConfig.Type = "simple";
        script = ''
          ${trialLib}
          counted_boot || exit 0
          sleep ${toString deadline}
          [ -e /dev/mapper/state ] && [ -z "$(no_reboot_reason)" ] || exit 0
          say "generation $gen hangs in the initrd; rebooting"
          if mountpoint -q /sysroot/mnt/state; then
            record /sysroot/mnt/state "hung in the initrd; rebooting"
          fi
          systemctl reboot --force
        '';
      };
    };
  };
}
