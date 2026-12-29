# The `minos` dispatcher: arguments, help, administrator rights and completion.
{ pkgs }:
let
  inherit (pkgs) lib;
  show = pkgs.writeShellScript "show" ''printf '[%s]' "$@"; echo'';
  inherit
    (lib.evalModules {
      specialArgs = { inherit pkgs; };
      modules = [
        ../modules/cli.nix
        { options.environment.systemPackages = lib.mkOption { type = lib.types.listOf lib.types.package; }; }
        {
          minos.cli.commands = {
            ext = {
              summary = "Extensions";
              actions.list = {
                summary = "Show them";
                run = "${show} list";
              };
              actions.enable = {
                summary = "Add one";
                arguments = "<name>";
                run = "${show} enable";
                root = true;
              };
            };
            update = {
              summary = "Update the system";
              defaultAction = "install";
              actions.install = {
                summary = "Download it";
                run = "${show} pull";
              };
            };
            agent = {
              summary = "Workspaces";
              arguments = "<command>";
              run = "${show} agent";
            };
          };
        }
      ];
    })
    config
    ;
  cli = import ../lib/minos-cli.nix {
    inherit pkgs;
    inherit (config.minos.cli) commands;
    sudo = "${show} sudo";
  };
in
pkgs.runCommand "minos-cli-test" { nativeBuildInputs = [ pkgs.fish ]; } ''
  PATH=${cli}/bin:$PATH
  is() { [ "$1" = "$2" ] || { echo "expected: $2"; echo "got:      $1"; exit 1; }; }
  has() { case "$1" in *"$2"*) ;; *) echo "no \"$2\" in: $1"; exit 1 ;; esac; }
  fails() { ! "$@" > out 2>&1 || { echo "should fail: $*"; exit 1; }; }

  # Arguments arrive unchanged, spaces and flags included.
  is "$(minos ext list --repo "/a b" "")" "[list][--repo][/a b][]"
  is "$(minos agent send 'hi there' --json)" "[agent][send][hi there][--json]"
  is "$(minos agent --help)" "[agent][--help]"
  # Only an action that needs them asks for administrator rights.
  is "$(minos ext enable dev-core)" "[sudo][--][${show}][enable][dev-core]"
  is "$(minos update)" "[pull]"

  for help in "" help --help -h; do has "$(minos $help)" "Update the system"; done
  has "$(minos)" "mise use"
  for help in "ext" "ext --help" "help ext" "ext enable --help"; do has "$(minos $help)" "enable <name>"; done
  has "$(minos update --help)" "when no action is given"
  fails minos exT
  has "$(cat out)" 'no command "exT"'
  fails minos ext remove x
  has "$(cat out)" 'no action "remove"'

  # The builder's own Bash has no programmable completion.
  cat > complete.sh <<'EOS'
  source ${cli}/share/bash-completion/completions/minos
  COMP_WORDS=("$@"); COMP_CWORD=$(($# - 1)); _minos; echo "''${COMPREPLY[*]}"
  EOS
  is "$(${lib.getExe pkgs.bashInteractive} complete.sh minos u)" "update"
  is "$(${lib.getExe pkgs.bashInteractive} complete.sh minos ext "")" "enable list"
  is "$(HOME=$PWD fish -c 'source ${cli}/share/fish/vendor_completions.d/minos.fish; complete -C"minos ext e"' | cut -f1)" "enable"
  touch $out
''
