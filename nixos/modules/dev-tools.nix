# mise: how people install command-line tools and language runtimes on MinOS. Tools go to the
# user's own (encrypted) home, need no root and no reboot, and are not part of the OS image.
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.devTools;

  # The stock package hard-codes the full git, which brings Python and Perl into the image.
  mise = (pkgs.mise.override { git = pkgs.gitMinimal; }).overrideAttrs { doCheck = false; };

  settings = (pkgs.formats.toml { }).generate "mise-config.toml" {
    settings = {
      # On NixOS mise builds Node, Python, Ruby and Erlang from source unless told otherwise.
      # nix-ld below runs the precompiled ones.
      all_compile = false;
      # Trust a project's config by content, not by path: an agent that can write to a workspace
      # could otherwise add a hook that runs as the user, outside its sandbox, on the next `cd`.
      paranoid = [ "config" ];
    };
  };
in
{
  options.minos.devTools.enable = lib.mkOption {
    type = lib.types.bool;
    default = config.minos.cosmic.enable;
    defaultText = lib.literalExpression "config.minos.cosmic.enable";
    description = ''
      Ship mise, with defaults for MinOS in /etc/mise (users can override them in
      ~/.config/mise), and nix-ld, so that ordinary Linux programs run.
    '';
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ mise ];
    environment.etc."mise/config.toml".source = settings;

    programs.nix-ld.enable = true;

    # Programs started from the desktop find installed tools through the shims, after the system's own.
    environment.extraInit = ''
      if [ -n "''${HOME:-}" ]; then
        export PATH="$PATH:$HOME/.local/share/mise/shims"
      fi
    '';

    # Terminals follow the project: versions and environment change on `cd`.
    programs.bash.interactiveShellInit = ''
      if [ "$EUID" != 0 ]; then
        eval "$(${lib.getExe mise} activate bash)"
      fi
    '';
  };
}
