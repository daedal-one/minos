# Command-line tools people expect on any Linux desktop, on top of NixOS' own core set
# (coreutils, grep, sed, awk, find, tar, curl, less, ps, ip, ssh, nano).
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.baseTools;

  # gitMinimal has no man pages (`git help` opens them); copy them from the full git, whose
  # Python and Perl must not become a runtime dependency.
  gitManPages = pkgs.runCommand "git-man-pages-${pkgs.git.version}" { disallowedReferences = [ pkgs.git ]; } ''
    mkdir -p $out/share
    cp -rL ${pkgs.git}/share/man $out/share/man
  '';
in
{
  options.minos.baseTools.enable = lib.mkOption {
    type = lib.types.bool;
    default = config.minos.cosmic.enable;
    defaultText = lib.literalExpression "config.minos.cosmic.enable";
    description = ''
      Install everyday command-line tools and their man pages. On by default on the desktop.
      Nothing here may bring Python or Perl into the image (see `minos.cosmic.pureRust`).
    '';
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = with pkgs; [
      # Files and text
      file
      jq
      rsync
      tree
      unzip
      vim
      zip
      # The full git needs Python and Perl (git send-email, gitk, git svn).
      gitMinimal
      gitManPages
      # Processes
      htop
      lsof
      psmisc # killall, pstree, fuser
      strace
      # Network and hardware
      dnsutils # dig, nslookup
      pciutils # lspci
      usbutils # lsusb
    ];

    # Man pages only: the minimal profile turns all documentation off, and the NixOS manual
    # describes a configuration.nix that MinOS does not have.
    documentation = {
      enable = true;
      man.enable = true;
      doc.enable = false;
      info.enable = false;
      nixos.enable = false;
    };
  };
}
