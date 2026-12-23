# SELinux with a small policy of our own (policy.py). The bare-metal image uses it log-only.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.minos.selinux;
  version = "33";

  policy = pkgs.runCommand "minos-selinux-policy" { nativeBuildInputs = [ pkgs.checkpolicy ]; } ''
    mkdir -p $out/policy $out/contexts/files
    ${pkgs.python3}/bin/python3 ${./policy.py} > policy.conf
    checkpolicy -c ${version} -U allow -o $out/policy/policy.${version} policy.conf
    cp ${fileContexts} $out/contexts/files/file_contexts
  '';

  # What systemd labels when it creates it, and udev when a device appears.
  fileContexts = pkgs.writeText "file_contexts" ''
    /etc(/.*)?                system_u:object_r:etc_t
    /home(/[^/]+)?            system_u:object_r:home_t
    /run/user/[^/]+           system_u:object_r:user_run_t
    /dev(/.*)?                system_u:object_r:dev_t
    /dev/(null|zero|full|random|urandom|tty|ptmx)  -c  system_u:object_r:safe_dev_t
  '';

  configFile = pkgs.writeText "selinux-config" ''
    SELINUX=${if cfg.enforcing then "enforcing" else "permissive"}
    SELINUXTYPE=minos
  '';
in
{
  options.minos.selinux = {
    enable = lib.mkEnableOption "SELinux as a second barrier around AI agents and sandboxed apps";
    enforcing = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Refuse what the policy does not allow, instead of only logging it.";
    };
  };

  config = lib.mkIf cfg.enable {
    systemd.package = pkgs.systemd.override { withSelinux = true; };
    security.lsm = [ "selinux" ];
    boot.kernelParams = [ "enforcing=${if cfg.enforcing then "1" else "0"}" ];

    # systemd loads the policy at the start of the initrd, before anything is mounted.
    boot.initrd.systemd.contents = {
      "/etc/selinux/config".source = configFile;
      "/etc/selinux/minos/policy/policy.${version}".source = "${policy}/policy/policy.${version}";
      "/etc/selinux/minos/contexts/files/file_contexts".source = fileContexts;
    };
    environment.etc = {
      "selinux/config".source = configFile;
      "selinux/minos".source = policy;
    };

    # Created before systemd could label them.
    systemd.tmpfiles.rules = [
      "Z /etc - - - -"
      "z /home - - - -"
      "z /home/* - - - -"
    ];
  };
}
