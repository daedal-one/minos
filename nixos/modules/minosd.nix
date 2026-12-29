{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.daemon;
  system = pkgs.stdenv.hostPlatform.system;
  minosdPkg = cfg.package;
in
{
  options.minos.daemon = {
    enable = lib.mkOption {
      type = lib.types.bool;
      default = config.minos.uxp.enable;
      defaultText = lib.literalExpression "config.minos.uxp.enable";
      description = ''
        Whether to enable `minosd`, the shared per-user MinOS session, Bubble,
        Generative UI / SEP-1865 MCP Apps, persistent PTY, and guarded UI
        personalization daemon used across both COSMIC and AgentShell.
      '';
    };

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.minosd;
      defaultText = lib.literalExpression "self.packages.<system>.minosd";
      description = "Package providing the `minosd` daemon and `minosctl` CLI binaries.";
    };

    httpListen = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1:4319";
      description = "Loopback HTTP/1.1 + RFC 6455 WebSocket listen address for `minosd`.";
    };

    dataDir = lib.mkOption {
      type = lib.types.str;
      default = "%h/.local/share/minos";
      description = "Per-user persistent state, bubble metadata, and trace directory (supports systemd unit specifiers such as `%h`).";
    };

    defaultHarness = lib.mkOption {
      type = lib.types.str;
      default = "claude-code";
      description = "Default execution harness for newly created bubbles (`claude-code`, `codex`, `gemini`, `dsh`, `opencode`, or `mock`).";
    };

    staticDir = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = "Optional static web assets directory served by `minosd` for AgentShell.";
    };
  };

  config = lib.mkIf cfg.enable {
    # `minosdPkg` builds `crates/minosd`, installing both `bin/minosd` and `bin/minosctl`.
    environment.systemPackages = [
      minosdPkg
    ];

    minos.cli.commands.agent = {
      summary = "Assistant workspaces: list them, send a request, approve an action";
      arguments = "<command>";
      run = "${minosdPkg}/bin/minosctl";
      order = 40;
    };

    systemd.user.services.minosd = {
      description = "MinOS shared session, Bubble, GenUI/MCP Apps, PTY, and UI adaptation daemon";
      wantedBy = [
        "default.target"
        "graphical-session.target"
      ];
      wants = lib.optional config.minos.uxp.enable "uxp-mcp-bridge.service";
      after = [
        "minos-hud-tokens.service"
        "uxp-mcp-bridge.service"
      ];
      unitConfig.ConditionUser = "!@system";
      path = [
        minosdPkg
        pkgs.bash
        pkgs.coreutils
        "/run/current-system/sw" # the harnesses, and what they and terminals run
      ] ++ lib.optional config.minos.uxp.enable self.packages.${system}.uxp-mcp-bridge;
      serviceConfig = {
        Environment = [
          "MINOSD_HTTP_ADDR=${cfg.httpListen}"
          "MINOSD_HTTP_LISTEN=${cfg.httpListen}"
          "MINOSD_DATA_DIR=${cfg.dataDir}"
          "MINOSD_DEFAULT_HARNESS=${cfg.defaultHarness}"
        ] ++ lib.optional (cfg.staticDir != null) "MINOSD_STATIC_DIR=${cfg.staticDir}";
        ExecStart = lib.concatStringsSep " " (
          [
            "${minosdPkg}/bin/minosd"
            "--http-listen"
            (lib.escapeShellArg cfg.httpListen)
            "--data-dir"
            (lib.escapeShellArg cfg.dataDir)
            "--default-harness"
            (lib.escapeShellArg cfg.defaultHarness)
          ]
          ++ lib.optionals (cfg.staticDir != null) [
            "--static-dir"
            (lib.escapeShellArg (toString cfg.staticDir))
          ]
        );
        Restart = "on-failure";
        RestartSec = 2;
      };
    };
  };
}
