# The `minos` command: one entry point for managing the system (docs/minos-command.md).
# Every module registers what it offers, so help and completion match the image.
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.cli;

  entry = {
    summary = lib.mkOption {
      type = lib.types.str;
      description = "One line for the help, without a full stop.";
    };
    run = lib.mkOption {
      type = lib.types.str;
      default = "";
      description = "Command line to run, as shell words with an absolute path; the user's arguments follow.";
    };
    arguments = lib.mkOption {
      type = lib.types.str;
      default = "";
      description = "Its arguments, as shown in the help. A command with arguments and no actions prints its own help.";
    };
    root = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether it needs administrator rights; it then runs through sudo.";
    };
  };

  status = pkgs.writeShellScript "minos-status" ''
    export PATH=${lib.makeBinPath [ pkgs.coreutils pkgs.gnugrep pkgs.jq ]}
    . /etc/os-release
    generation=$(grep -oE 'minos\.gen=[0-9]+' /proc/cmdline | cut -d= -f2)
    echo "MinOS ''${generation:+generation $generation }(''${VERSION_ID:-unknown})"

    status=/run/minos/update-status.json
    if [ -r "$status" ]; then
      jq -r --argjson running "''${generation:-0}" '
        (if (.staged_generation // 0) > $running then "generation \(.staged_generation) is ready; restart to use it"
         elif (.available_generation // 0) > $running then "generation \(.available_generation) is available; run `minos update`"
         else "up to date" end)
        + (if (.last_checked_unix // 0) > 0 then " (checked \(.last_checked_unix | strflocaltime("%Y-%m-%d %H:%M")))" else "" end)
        | "Updates: " + .' "$status"
    elif [ -n "$generation" ]; then
      echo "Updates: not checked yet; run \`minos update check\`"
    fi

    active=/run/uxp/active-extensions.json
    if [ -r "$active" ]; then
      jq -r '[.extensions[].statement.name] | "Extensions: " + if . == [] then "none" else join(", ") end' "$active"
    fi
  '';
in
{
  options.minos.cli.commands = lib.mkOption {
    default = { };
    description = "Subcommands of `minos`.";
    type = lib.types.attrsOf (
      lib.types.submodule {
        options = entry // {
          order = lib.mkOption {
            type = lib.types.int;
            default = 100;
            description = "Position in the help; lower comes first.";
          };
          actions = lib.mkOption {
            type = lib.types.attrsOf (lib.types.submodule { options = entry; });
            default = { };
            description = "Its actions, instead of `run`.";
          };
          defaultAction = lib.mkOption {
            type = lib.types.str;
            default = "";
            description = "Action when none is given; empty shows the help.";
          };
        };
      }
    );
  };

  config = {
    minos.cli.commands.status = {
      summary = "Version, updates and extensions of this computer";
      run = "${status}";
      order = 10;
    };
    environment.systemPackages = [ (import ../lib/minos-cli.nix { inherit pkgs; inherit (cfg) commands; }) ];
  };
}
