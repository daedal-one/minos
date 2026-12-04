{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.uxp;
in
{
  options.minos.uxp = {
    enable = lib.mkEnableOption "MinOS UXP desktop fabric and MCP bridge services";
    mountPoint = lib.mkOption {
      type = lib.types.str;
      default = "/uxp";
      description = "POSIX mountpoint for uxp-fs.";
    };
  };

  config = lib.mkIf cfg.enable {
    # Wire uxp-mcp-bridge as a per-user systemd service exposing /uxp/dev/<host>/ipc/mcp
    systemd.user.services.uxp-mcp-bridge = {
      description = "MinOS capability-gated UXP <-> MCP bridge";
      wantedBy = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
      serviceConfig = {
        ExecStart = "${self.packages.${pkgs.stdenv.hostPlatform.system}.uxp-mcp-bridge}/bin/uxp-mcp-bridge";
        Restart = "on-failure";
      };
    };
  };
}
