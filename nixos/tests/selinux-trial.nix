# What the VM tests share when they run with SELinux: `mode` is null, "permissive" or "enforcing".
{ lib, pkgs, mode }:
let
  on = mode != null;
in
{
  suffix = lib.optionalString on "-selinux-${mode}";

  module = {
    imports = [ ../modules/selinux ];
    minos.selinux = lib.mkIf on {
      enable = true;
      enforcing = mode == "enforcing";
    };
    environment.systemPackages = lib.optionals on [ pkgs.libselinux ];
    services.journald.settings.Journal = lib.mkIf on { Audit = "yes"; RateLimitBurst = 0; };
  };
  # The VM's store comes from the host without labels.
  store = lib.optionalAttrs on {
    virtualisation.fileSystems."/nix/store".options = [ "context=system_u:object_r:store_t" ];
  };

  begin = lib.optionalString on ''
    assert machine.succeed("getenforce").strip().lower() == "${mode}"
    assert machine.succeed("getpidcon 1").strip() == "system_u:system_r:os_t"
    machine.succeed("getfilecon /nix/store /run/current-system/sw/bin/sh /etc /etc/passwd /home >&2")
  '';
  # Prints what the policy refused, or would have.
  denials = lib.optionalString on ''
    machine.execute("journalctl -b --no-pager -o cat | grep -a 'avc: *denied' > /tmp/avc")
    print("AVC-COUNT", machine.succeed("wc -l < /tmp/avc"))
    print("AVC-SUMMARY\n" + machine.succeed(
        "sed -E 's/.*denied +(\\{[^}]*\\}).*comm=(\"[^\"]*\"|[^ ]*).*scontext=[^ ]*:([a-z_]+) tcontext=[^ ]*:([a-z_]+) tclass=([a-z_0-9]+).*/\\3 -> \\4:\\5 \\1 \\2/' /tmp/avc | sort | uniq -c | sort -rn | head -80"
    ))
    # Requests the policy cannot answer are allowed, but each logs an error.
    machine.fail("journalctl -b --no-pager -o cat | grep -aE -m 5 'SELINUX_ERR|audit: type=(1122|1401)|Unknown (class|permission)' >&2")
    # Nothing outside the two confined domains may ever be refused anything.
    machine.fail("grep -v -E 'scontext=[^ ]*:(agent_t|app_t)( |$)' /tmp/avc >&2")
  '';
}
