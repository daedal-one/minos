"""Writes the MinOS SELinux policy (checkpolicy source).

Everything runs in os_t, which may do anything, except AI agents (agent_t) and sandboxed apps
(app_t). bubblewrap already confines both; these domains are the second barrier. Classes that are
not declared here (network sockets among them) are allowed: compile with `checkpolicy -U allow`.
"""

FILE = """ioctl read write create getattr setattr lock relabelfrom relabelto append map unlink link
rename execute quotaon mounton audit_access open execmod watch watch_mount watch_sb watch_with_perm
watch_reads""".split()
SOCKET = """ioctl read write create getattr setattr lock relabelfrom relabelto append map bind connect
listen accept getopt setopt shutdown recvfrom sendto name_bind""".split()
CAP = """chown dac_override dac_read_search fowner fsetid kill setgid setuid setpcap linux_immutable
net_bind_service net_broadcast net_admin net_raw ipc_lock ipc_owner sys_module sys_rawio sys_chroot
sys_ptrace sys_pacct sys_admin sys_boot sys_nice sys_resource sys_time sys_tty_config mknod lease
audit_write audit_control setfcap""".split()
CAP2 = "mac_override mac_admin syslog wake_alarm block_suspend audit_read perfmon bpf checkpoint_restore".split()

CLASSES = {
    "security": """compute_av compute_create compute_member check_context load_policy compute_relabel
        compute_user setenforce setbool setsecparam setcheckreqprot read_policy validate_trans""".split(),
    "process": """fork transition sigchld sigkill sigstop signull signal ptrace getsched setsched
        getsession getpgid setpgid getcap setcap share getattr setexec setfscreate noatsecure siginh
        setrlimit rlimitinh dyntransition setcurrent execmem execstack execheap setkeycreate
        setsockcreate getrlimit""".split(),
    "process2": ["nnp_transition", "nosuid_transition"],
    "capability": CAP,
    "capability2": CAP2,
    "cap_userns": CAP,
    "cap2_userns": CAP2,
    "user_namespace": ["create"],
    "bpf": ["map_create", "map_read", "map_write", "prog_load", "prog_run"],
    "fd": ["use"],
    "file": FILE + ["execute_no_trans", "entrypoint"],
    "dir": FILE + ["add_name", "remove_name", "reparent", "search", "rmdir"],
    "lnk_file": FILE,
    "chr_file": FILE,
    "blk_file": FILE,
    "sock_file": FILE,
    "fifo_file": FILE,
    "filesystem": """mount remount unmount getattr relabelfrom relabelto associate quotamod quotaget
        watch""".split(),
    "unix_stream_socket": SOCKET + ["connectto"],
    "unix_dgram_socket": SOCKET,
    # The kernel's own, then what systemd asks about before it acts on a unit or on itself. It logs an
    # error on every request if they are missing.
    "system": """ipc_info syslog_read syslog_mod syslog_console module_request module_load
        firmware_load kexec_image_load kexec_initramfs_load policy_load x509_certificate_load
        halt reboot status start stop enable disable reload exit""".split(),
    "service": "start stop status reload enable disable".split(),
}
# By position: the kernel's initial SIDs 1 to 7.
SIDS = {
    "kernel": "os_t", "security": "security_t", "unlabeled": "os_file_t", "fs": "os_file_t",
    "file": "os_file_t", "file_labels": "os_file_t", "init": "os_t",
}
DOMAINS = ["os_t", "agent_t", "app_t"]
FILES = {
    "os_file_t": "anything without a label of its own",
    "store_t": "/nix/store",
    "etc_t": "/etc",
    "home_t": "home directories",
    "secret_t": "~/.ssh, ~/.gnupg",
    "minos_data_t": "MinOS's own directories in a home: agent credentials, bubbles",
    "agent_data_t": "the workspace and private home of an agent, and its temporary files",
    "user_run_t": "/run/user/UID",
    "minos_run_t": "MinOS sockets and tokens in /run/user/UID",
    "agent_sock_t": "the only socket of the host that agents may use",
    "tmpfs_t": "", "dev_t": "", "safe_dev_t": "/dev/null and the like", "devpts_t": "",
    "proc_t": "", "sysctl_t": "", "sysfs_t": "", "cgroup_t": "", "fuse_t": "", "security_t": "",
}
READ = "{ ioctl read getattr lock open map }"
LIST = "{ ioctl read getattr lock open search watch watch_reads }"
CHANGE = "{ " + " ".join(p for p in FILE if p not in
    ("relabelfrom", "relabelto", "quotaon", "mounton", "execmod", "watch_mount", "watch_sb")) + " }"
INHERITED = "{ ioctl read write getattr append lock getopt setopt shutdown }"

RULES = f"""
allow os_t {{ domain file_type }}:{{ {' '.join(CLASSES)} }} *;
allow {{ domain file_type }} {{ domain file_type }}:filesystem associate;

# Shared by agents and apps.
allow boxed self:{{ process fd file dir lnk_file fifo_file sock_file unix_stream_socket unix_dgram_socket }} *;
allow boxed os_t:fd use;
allow boxed os_t:process sigchld;
allow boxed os_t:fifo_file {INHERITED.replace('getopt setopt shutdown ', '')};
allow boxed os_t:{{ unix_stream_socket unix_dgram_socket }} {INHERITED};
allow boxed store_t:file {{ ioctl read getattr lock open map execute execute_no_trans entrypoint }};
allow boxed {{ store_t etc_t tmpfs_t proc_t sysctl_t }}:dir {LIST};
allow boxed {{ store_t etc_t tmpfs_t proc_t sysctl_t }}:lnk_file {{ read getattr }};
allow boxed {{ etc_t tmpfs_t proc_t sysctl_t }}:file {READ};
allow boxed {{ safe_dev_t devpts_t }}:chr_file {CHANGE};
allow boxed devpts_t:dir {LIST};
allow boxed dev_t:dir {LIST};
allow boxed file_type:filesystem getattr;

# Agents.
type_transition agent_t tmpfs_t:file agent_data_t;
allow agent_t agent_data_t:{{ file lnk_file sock_file fifo_file }} {CHANGE};
allow agent_t agent_data_t:file {{ execute_no_trans entrypoint execmod }};
allow agent_t agent_data_t:dir {{ {CHANGE[2:-2]} add_name remove_name reparent search rmdir }};
allow agent_t agent_sock_t:sock_file {{ write getattr }};
allow agent_t os_t:unix_stream_socket connectto;
# Its MCP configuration, bound into its sandbox. It may not search the directories above.
allow agent_t minos_data_t:file {READ};

# Apps. Files of the user are bound or passed in by their sandbox, so all of home_t is allowed.
allow app_t {{ home_t user_run_t tmpfs_t fuse_t }}:{{ file lnk_file sock_file fifo_file }} {CHANGE};
allow app_t {{ home_t user_run_t tmpfs_t fuse_t }}:dir {{ {CHANGE[2:-2]} add_name remove_name reparent search rmdir }};
allow app_t {{ home_t tmpfs_t }}:file {{ execute_no_trans execmod }};
allow app_t os_t:unix_stream_socket connectto;
allow app_t {{ dev_t }}:chr_file {CHANGE};
allow app_t {{ sysfs_t os_file_t }}:dir {LIST};
allow app_t {{ sysfs_t os_file_t }}:lnk_file {{ read getattr }};
allow app_t {{ sysfs_t os_file_t }}:file {READ};
# Browsers build their own sandbox from these.
allow app_t self:user_namespace create;
allow app_t self:{{ cap_userns cap2_userns }} *;

# Names that MinOS and the user create below directories of a known type.
type_transition os_t home_t:dir secret_t ".ssh";
type_transition os_t home_t:dir secret_t ".gnupg";
type_transition os_t home_t:dir minos_data_t "minos";
type_transition os_t user_run_t:dir minos_run_t "minos-mcp";
type_transition os_t minos_run_t:sock_file agent_sock_t "minosd-agent.sock";
type_transition os_t minos_run_t:sock_file agent_sock_t "uxp-mcp-bridge.mcp.sock";

neverallow boxed os_t:process {{ ptrace transition dyntransition signal sigkill sigstop }};
neverallow boxed {{ secret_t minos_run_t security_t }}:{{ file sock_file dir }} *;
neverallow boxed {{ domain file_type }}:{{ system service }} *;
neverallow boxed self:{{ capability capability2 bpf }} *;
neverallow agent_t home_t:{{ file dir sock_file }} *;
neverallow app_t agent_data_t:{{ file dir }} *;
"""

XATTR = "ext2 ext3 ext4 xfs btrfs overlay erofs squashfs f2fs".split()
TASK = "pipefs sockfs eventpollfs".split()
TRANS = {"tmpfs": "tmpfs_t", "shm": "tmpfs_t", "hugetlbfs": "tmpfs_t", "mqueue": "tmpfs_t",
         "devtmpfs": "dev_t", "devpts": "devpts_t"}
GENFS = [("proc", "/", "proc_t"), ("proc", "/sys", "sysctl_t"), ("sysfs", "/", "sysfs_t"),
         ("cgroup2", "/", "cgroup_t"), ("fuse", "/", "fuse_t"), ("fuseblk", "/", "os_file_t"),
         ("selinuxfs", "/", "security_t"), ("vfat", "/", "os_file_t"), ("9p", "/", "store_t"),
         ("virtiofs", "/", "store_t"), ("ramfs", "/", "os_file_t"), ("rootfs", "/", "os_file_t")]


def ctx(t):
    return f"system_u:{'system_r' if t in DOMAINS else 'object_r'}:{t}"


out = [f"class {c}" for c in CLASSES]
out += [f"sid {s}" for s in SIDS]
out += [f"class {c} {{ {' '.join(p)} }}" for c, p in CLASSES.items()]
out += ["policycap nnp_nosuid_transition;", "policycap open_perms;"]
out += ["attribute domain;", "attribute boxed;", "attribute file_type;"]
out += [f"type {d}, domain{'' if d == 'os_t' else ', boxed'};" for d in DOMAINS]
out += [f"type {f}, file_type;" + (f" # {why}" if why else "") for f, why in FILES.items()]
out.append(RULES)
out += ["role object_r;", f"role object_r types {{ {' '.join(FILES)} }};"]
out += ["role system_r;", f"role system_r types {{ {' '.join(DOMAINS)} }};"]
out.append("user system_u roles { system_r object_r };")
out += [f"sid {s} {ctx(t)}" for s, t in SIDS.items()]
out += [f"fs_use_xattr {f} {ctx('os_file_t')};" for f in XATTR]
out += [f"fs_use_task {f} {ctx('os_t')};" for f in TASK]
out += [f"fs_use_trans {f} {ctx(t)};" for f, t in TRANS.items()]
out += [f"genfscon {f} {p} {ctx(t)}" for f, p, t in GENFS]
print("\n".join(out))
