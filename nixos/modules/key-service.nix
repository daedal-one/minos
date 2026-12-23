# The key service of docs/key-protection.md, section 3: holds the UXP keys of this computer's users
# where none of their programs can read them. nixos/tests/key-service.nix tries to get at them.
{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.keyService;
  sandbox = import ../lib/sandbox.nix;
  system = pkgs.stdenv.hostPlatform.system;
  bin = "${cfg.package}/bin/uxp-keyd";
  stateDir = "/var/lib/uxp-key";
in
{
  options.minos.keyService = {
    enable = lib.mkOption {
      type = lib.types.bool;
      default =
        config.minos.bareMetal.enable
        && config.minos.approvalScreen.enable
        && (self.packages.${system} ? uxp-keyd);
      defaultText = lib.literalExpression "config.minos.bareMetal.enable && config.minos.approvalScreen.enable && (self.packages.<system> ? uxp-keyd)";
      description = "Whether to run the UXP key service. It needs a TPM 2.0 and Secure Boot.";
    };

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.uxp-keyd;
      defaultText = lib.literalExpression "self.packages.<system>.uxp-keyd";
      description = "Package providing `uxp-keyd`.";
    };

    agentUid = lib.mkOption {
      type = lib.types.nullOr lib.types.ints.positive;
      default = null;
      description = ''
        UID of the UXP agent, the only program that gets signatures. It has to be a system user:
        with a person's own UID, every program of that person could ask for them.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = config.minos.approvalScreen.enable;
        message = "minos.keyService asks for the PIN on the approval screen: set minos.approvalScreen.enable.";
      }
      {
        assertion = cfg.agentUid == null || cfg.agentUid < 1000;
        message = "minos.keyService.agentUid has to be a system user.";
      }
    ];

    users.groups.uxp-key = { };
    users.users.uxp-key = {
      isSystemUser = true;
      group = "uxp-key";
      home = stateDir;
    };
    systemd.tmpfiles.rules = [
      "d /run/uxp-key 0755 uxp-key uxp-key -"
    ];
    services.udev.packages = [
      (pkgs.writeTextDir "lib/udev/rules.d/72-minos-tpm.rules" ''
        SUBSYSTEM=="tpmrm", KERNEL=="tpmrm0", GROUP="uxp-key", MODE="0660"
      '')
    ];

    systemd.services.uxp-keyd = {
      description = "UXP key service";
      wantedBy = [ "multi-user.target" ];
      wants = [ "dev-tpmrm0.device" ];
      after = [ "dev-tpmrm0.device" "uxp-approve-broker.service" ];
      # The TPM library reports every wrong PIN as an error of its own.
      environment.TSS2_LOG = "all+none";
      serviceConfig = sandbox.strict // {
        User = "uxp-key";
        ExecStart = "${bin} serve" + lib.optionalString (cfg.agentUid != null) " --agent-uid ${toString cfg.agentUid}";
        Restart = "on-failure";
        RestartSec = 5;
        # The socket is for everyone; the service looks at who calls.
        RuntimeDirectory = "uxp-key";
        RuntimeDirectoryMode = "0755";
        StateDirectory = "uxp-key";
        StateDirectoryMode = "0700";
        UMask = "0077";
        # The TPM and nothing else. PrivateDevices would hide it.
        PrivateDevices = false;
        DevicePolicy = "closed";
        DeviceAllow = [ "/dev/tpmrm0 rw" ];
        ReadWritePaths = [ "-/run/uxp-approve" ];
        # Keys stay in memory, and out of swap and crash dumps.
        LimitMEMLOCK = "infinity";
        MemorySwapMax = 0;
        LimitCORE = 0;
      };
    };

    # Unlocks the user's keys for as long as they are logged in.
    systemd.user.services.uxp-key-login = {
      description = "Unlock the UXP keys while logged in";
      wantedBy = [ "default.target" ];
      unitConfig = {
        ConditionUser = "!@system";
        StartLimitIntervalSec = 0;
      };
      serviceConfig = sandbox.user // {
        ExecStart = "${bin} login";
        ReadWritePaths = [ "%h" ];
        Restart = "on-failure";
        RestartSec = 5;
      };
    };

    environment.systemPackages = [ cfg.package ];

    # As the approval screen's state: outside persist/, so that no rollback brings back a key opened
    # with an old PIN.
    systemd.services.minos-key-state = lib.mkIf config.minos.bareMetal.enable {
      description = "Prepare the persistent key service state directory";
      unitConfig = {
        DefaultDependencies = false;
        RequiresMountsFor = "/mnt/state";
      };
      serviceConfig = sandbox.early // {
        Type = "oneshot";
        RemainAfterExit = true;
        ReadWritePaths = "/mnt/state";
        ExecStart = "${pkgs.coreutils}/bin/install -d -m 0700 /mnt/state/uxp-key";
      };
    };
    fileSystems = lib.mkIf config.minos.bareMetal.enable {
      ${stateDir} = {
        device = "/mnt/state/uxp-key";
        fsType = "none";
        options = [
          "bind"
          "nofail"
          "x-systemd.before=local-fs.target"
          "x-systemd.requires=minos-key-state.service"
        ];
      };
    };
  };
}
