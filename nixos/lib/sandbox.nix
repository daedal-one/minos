# systemd sandbox settings shared by the MinOS units. A unit starts from one of these sets and
# states its exceptions, with the reason, beside its definition.
let
  # No mount namespace: cannot change what the unit sees, so it cannot break its mounts either.
  restrict = {
    NoNewPrivileges = true;
    LockPersonality = true;
    MemoryDenyWriteExecute = true;
    RestrictNamespaces = true;
    RestrictRealtime = true;
    RestrictSUIDSGID = true;
    SystemCallArchitectures = "native";
  };

  kernel = {
    ProtectClock = true;
    ProtectControlGroups = true;
    ProtectHostname = true;
    ProtectKernelLogs = true;
    ProtectKernelModules = true;
    ProtectKernelTunables = true;
    SystemCallFilter = "@system-service";
  };
in
rec {
  inherit restrict;

  # System units before local-fs.target (DefaultDependencies=no): strict without PrivateTmp, whose
  # implicit ordering after systemd-tmpfiles-setup would form a cycle there.
  early = restrict // kernel // {
    ProtectSystem = "strict";
    ProtectHome = true;
    ProtectProc = "invisible";
    PrivateDevices = true;
    PrivateNetwork = true;
    IPAddressDeny = "any";
    RestrictAddressFamilies = "AF_UNIX";
    CapabilityBoundingSet = "";
  };

  # System units: read-only file system, no network, no capabilities.
  strict = early // {
    PrivateTmp = true;
  };

  # uxp-boot blessing and staging: they rewrite the ESP and the state volume, and copy persist/
  # checkpoints with their owners and modes. So no capability limit and no RestrictSUIDSGID: a
  # copy that fails on a setgid directory would fall back to one that loses ownership.
  updateState = strict // {
    RestrictSUIDSGID = false;
    CapabilityBoundingSet = "~CAP_SYS_ADMIN CAP_SYS_BOOT CAP_SYS_MODULE CAP_SYS_PTRACE CAP_SYS_RAWIO CAP_SYS_TIME CAP_NET_ADMIN";
  };

  # User units. The user manager needs a user namespace for these, which rules out setuid helpers.
  user = restrict // kernel // {
    PrivateUsers = true;
    ProtectSystem = "strict";
    PrivateTmp = true;
    PrivateDevices = true;
    CapabilityBoundingSet = "";
    RestrictAddressFamilies = "AF_UNIX";
  };
}
