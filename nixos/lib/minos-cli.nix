# Builds the `minos` command and its shell completion from a set of subcommands; see
# nixos/modules/cli.nix for their fields.
{
  pkgs,
  commands,
  sudo ? "/run/wrappers/bin/sudo",
}:
let
  inherit (pkgs) lib;
  names = lib.sort (
    a: b: if commands.${a}.order == commands.${b}.order then a < b else commands.${a}.order < commands.${b}.order
  ) (lib.attrNames commands);
  actionNames = c: lib.attrNames c.actions;
  q = lib.escapeShellArg;

  table =
    rows:
    let
      width = lib.foldl' lib.max 0 (map (r: lib.stringLength r.left) rows);
    in
    lib.concatMapStrings (
      r: "  ${r.left}${lib.fixedWidthString (width + 2 - lib.stringLength r.left) " " ""}${r.right}\n"
    ) rows;
  synopsis = name: entry: name + lib.optionalString (entry.arguments != "") " ${entry.arguments}";

  mainHelp = pkgs.writeText "minos-help" ''
    Manage this MinOS computer.

    Usage: minos <command> [arguments]

    Commands:
    ${table (
      map (n: {
        left = n;
        right = commands.${n}.summary;
      }) names
    )}
    `minos <command> --help` says more about a command.
    For programming tools and languages, use `mise` (for example `mise use -g node`).
  '';
  commandHelp =
    name: c:
    pkgs.writeText "minos-help-${name}" (
      if c.actions == { } then
        "${c.summary}.\n\nUsage: minos ${synopsis name c}\n"
      else
        ''
          ${c.summary}.

          Usage: minos ${name} <action> [arguments]

          Actions:
          ${table (
            map (a: {
              left = synopsis a c.actions.${a};
              right =
                c.actions.${a}.summary
                + lib.optionalString (a == c.defaultAction) " (when no action is given)";
            }) (actionNames c)
          )}''
    );

  # Not `exec sudo minos`: sudo would then ask to run whatever `minos` is found first.
  start =
    entry:
    lib.optionalString entry.root ''[ "$(${pkgs.coreutils}/bin/id -u)" = 0 ] || exec ${sudo} -- ${entry.run} "$@"
        ''
    + ''exec ${entry.run} "$@"'';

  dispatch = name: c: ''
    ${name})
      ${lib.optionalString (c.actions != { } || c.arguments == "") ''
        case "''${1:-}" in
          -h | --help) exec ${pkgs.coreutils}/bin/cat ${commandHelp name c} ;;
        esac
      ''}
      ${
        if c.actions == { } then
          start c
        else
          ''
            action=''${1:-${c.defaultAction}}
            [ $# = 0 ] || shift
            case "''${1:-}" in
              -h | --help) action= ;;
            esac
            case "$action" in
            ${lib.concatMapStrings (a: ''
              ${a})
                ${start c.actions.${a}}
                ;;
            '') (actionNames c)}
            "") exec ${pkgs.coreutils}/bin/cat ${commandHelp name c} ;;
            *)
              echo "minos ${name}: there is no action \"$action\"" >&2
              ${pkgs.coreutils}/bin/cat ${commandHelp name c} >&2
              exit 2
              ;;
            esac''
      }
      ;;
  '';

  script = pkgs.writeShellScriptBin "minos" ''
    set -eu
    command=''${1:-help}
    [ $# = 0 ] || shift
    # `minos help ext` is `minos ext --help`.
    case "$command" in
    help | -h | --help)
      [ $# != 0 ] || exec ${pkgs.coreutils}/bin/cat ${mainHelp}
      command=$1
      set -- --help
      ;;
    esac
    case "$command" in
    ${lib.concatMapStrings (n: dispatch n commands.${n}) names}
    *)
      echo "minos: there is no command \"$command\"" >&2
      ${pkgs.coreutils}/bin/cat ${mainHelp} >&2
      exit 2
      ;;
    esac
  '';

  bash = pkgs.writeTextDir "share/bash-completion/completions/minos" ''
    _minos() {
      local cur=''${COMP_WORDS[COMP_CWORD]} words=
      if [ "$COMP_CWORD" = 1 ]; then
        words=${q (lib.concatStringsSep " " (names ++ [ "help" ]))}
      elif [ "$COMP_CWORD" = 2 ]; then
        case ''${COMP_WORDS[1]} in
        help) words=${q (lib.concatStringsSep " " names)} ;;
        ${lib.concatMapStrings (n: ''
          ${n}) words=${q (lib.concatStringsSep " " (actionNames commands.${n}))} ;;
        '') names}
        esac
      fi
      COMPREPLY=($(compgen -W "$words" -- "$cur"))
    }
    complete -o default -F _minos minos
  '';
  fish = pkgs.writeTextDir "share/fish/vendor_completions.d/minos.fish" (
    "complete -c minos -f\n"
    + lib.concatMapStrings (
      n:
      "complete -c minos -n __fish_use_subcommand -a ${n} -d ${q commands.${n}.summary}\n"
      + lib.concatMapStrings (
        a:
        "complete -c minos -n '__fish_seen_subcommand_from ${n}; and test (count (commandline -opc)) -eq 2' -a ${a} -d ${
          q commands.${n}.actions.${a}.summary
        }\n"
      ) (actionNames commands.${n})
    ) names
  );
in
pkgs.symlinkJoin {
  name = "minos-cli";
  paths = [
    script
    bash
    fish
  ];
}
