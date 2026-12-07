{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.uxp;
  system = pkgs.stdenv.hostPlatform.system;
  clipd = self.packages.${system}.uxp-clipd;
in
{
  options.minos.uxp = {
    enable = lib.mkEnableOption "MinOS UXP desktop fabric and MCP bridge services";
    mountPoint = lib.mkOption {
      type = lib.types.str;
      default = "/uxp";
      description = "POSIX mountpoint for uxp-fs.";
    };

    clipboard = {
      enable = lib.mkEnableOption ''
        the UXP clipboard bridge (`ipc/clip/current`): syncs the COSMIC Wayland clipboard with a
        host peer (`uxp-clipd host` on macOS) and mirrors values under /uxp/dev/<peer>/ipc/clip
      '';
      hostAddress = lib.mkOption {
        type = lib.types.str;
        default = "10.0.2.2:7390";
        description = "Host peer address. QEMU user networking maps 10.0.2.2 to the host's loopback.";
      };
      tokenFwCfgName = lib.mkOption {
        type = lib.types.str;
        default = "opt/minos/uxp-clip-token";
        description = "QEMU fw_cfg blob carrying the shared session token (`-fw_cfg name=…,file=…`).";
      };
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [
    {
      # Wire uxp-mcp-bridge as a per-user systemd service exposing control + MCP sockets
      systemd.user.services.uxp-mcp-bridge = {
        description = "MinOS capability-gated UXP <-> MCP bridge";
        wantedBy = [ "graphical-session.target" ];
        partOf = [ "graphical-session.target" ];
        serviceConfig = {
          ExecStart = "${self.packages.${system}.uxp-mcp-bridge}/bin/uxp-mcp-bridge --daemon";
          Restart = "on-failure";
          RestartSec = 2;
        };
      };
    }

    (lib.mkIf cfg.clipboard.enable {
      boot.kernelModules = [ "qemu_fw_cfg" ];
      environment.systemPackages = [
        clipd
        pkgs.wl-clipboard
      ];

      # fw_cfg blobs are root-only (0400); hand the token to the session users' group
      # through tmpfs so the user service can read it. Absent blob = bridge stays idle.
      systemd.services.uxp-clip-token = {
        description = "Expose the UXP clipboard session token from QEMU fw_cfg";
        wantedBy = [ "multi-user.target" ];
        after = [ "systemd-modules-load.service" ];
        serviceConfig = {
          Type = "oneshot";
          RemainAfterExit = true;
        };
        script = ''
          src=/sys/firmware/qemu_fw_cfg/by_name/${cfg.clipboard.tokenFwCfgName}/raw
          install -d -m 0750 -g users /run/minos
          if [ -r "$src" ]; then
            install -m 0440 -g users "$src" /run/minos/uxp-clip-token
          else
            echo "no fw_cfg token at $src; clipboard bridge disabled until one is provided"
          fi
        '';
      };

      systemd.user.services.uxp-clipd = {
        description = "UXP clipboard bridge (ipc/clip/current) to the host peer";
        wantedBy = [ "graphical-session.target" ];
        partOf = [ "graphical-session.target" ];
        after = [ "graphical-session.target" ];
        unitConfig.ConditionPathExists = "/run/minos/uxp-clip-token";
        path = [ pkgs.wl-clipboard ];
        serviceConfig = {
          ExecStart = "${clipd}/bin/uxp-clipd guest --connect ${cfg.clipboard.hostAddress} --token-file /run/minos/uxp-clip-token --uxp-root ${cfg.mountPoint}";
          Restart = "always";
          RestartSec = 3;
        };
      };
    })
  ]);
}
