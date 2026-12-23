//! The command line that runs an agent, and everything it starts, inside bubblewrap in its
//! own network namespace behind pasta:
//! `pasta -- minos-sandbox-helper (routes) -- bwrap -- minos-sandbox-helper (tty) -- program`.
//!
//! On Linux there is no way around it: without the tools nothing starts.

use std::ffi::{OsStr, OsString};
use std::io;
use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Where the agent-only `minosd` socket appears inside the sandbox.
pub const MINOSD_SOCKET: &str = "/run/minos/minosd.sock";
/// Where the capability-gated `uxp-mcp-bridge` MCP JSON-RPC socket appears inside the sandbox
/// (never the privileged `uxp-mcp-bridge.sock` control socket).
pub const MCP_BRIDGE_SOCKET: &str = "/run/minos/uxp-mcp-bridge.mcp.sock";
/// A directory only a sandbox has.
const MARKER: &str = "/run/minos-sandbox";

/// The sandbox's own address, its gateway and the address that forwards to the host's resolver.
const GUEST_ADDR: &str = "192.0.2.2";
const GATEWAY: &str = "192.0.2.1";
const DNS_FORWARD: &str = "192.0.2.3";
/// Private, link-local, carrier-grade NAT and multicast ranges: the LAN.
const BLOCKED_NETS: [&str; 6] = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
    "100.64.0.0/10",
    "224.0.0.0/4",
];
/// Variables of the launching process that reach the sandbox, besides those the caller names.
const BASE_ENV: [&str; 7] = ["PATH", "USER", "LOGNAME", "LANG", "LC_ALL", "TERM", "TZ"];
const CA_BUNDLE: &str = "/etc/ssl/certs/ca-certificates.crt";

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("sandbox unavailable: {0}")]
    Unavailable(String),
    #[error("sandbox refused: {0}")]
    Refused(String),
}

impl From<SandboxError> for io::Error {
    fn from(err: SandboxError) -> Self {
        // Never `NotFound`: callers treat that as "harness not installed".
        io::Error::new(io::ErrorKind::PermissionDenied, err.to_string())
    }
}

/// Whether this process already runs in a sandbox, so that what it spawns is confined.
pub fn inside() -> bool {
    Path::new(MARKER).is_dir()
}

#[cfg(not(target_os = "linux"))]
static UNSANDBOXED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Development and tests on systems without bubblewrap. Does not exist on Linux.
#[cfg(not(target_os = "linux"))]
pub fn allow_unsandboxed_for_dev() {
    UNSANDBOXED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether agents run without a sandbox. Always false on Linux.
pub fn unsandboxed() -> bool {
    #[cfg(not(target_os = "linux"))]
    {
        UNSANDBOXED.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(target_os = "linux")]
    {
        false
    }
}

/// Programs the sandbox is built from.
#[derive(Debug, Clone)]
pub struct Tools {
    pub bwrap: PathBuf,
    pub pasta: PathBuf,
    pub ip: PathBuf,
    pub helper: PathBuf,
    pub resolv_conf: PathBuf,
}

/// The store path fixed at build time by Nix, else the variable (non-Nix development builds).
macro_rules! tool {
    ($name:literal) => {{
        let path = option_env!($name)
            .map(PathBuf::from)
            .or_else(|| std::env::var_os($name).map(PathBuf::from))
            .ok_or_else(|| SandboxError::Unavailable(concat!($name, " is not set").into()))?;
        if !path.is_absolute() || !path.exists() {
            return Err(SandboxError::Unavailable(format!(
                "{} '{}' does not exist",
                $name,
                path.display()
            )));
        }
        path
    }};
}

impl Tools {
    pub fn system() -> Result<Self, SandboxError> {
        Ok(Self {
            bwrap: tool!("MINOS_SANDBOX_BWRAP"),
            pasta: tool!("MINOS_SANDBOX_PASTA"),
            ip: tool!("MINOS_SANDBOX_IP"),
            helper: tool!("MINOS_SANDBOX_HELPER"),
            resolv_conf: tool!("MINOS_SANDBOX_RESOLV_CONF"),
        })
    }
}

/// What the command line depends on outside the [`Sandbox`] itself.
#[derive(Debug, Clone)]
pub struct Host {
    /// The user's home and runtime directory: nothing bound may contain them, and nothing in
    /// the runtime directory may be bound at all.
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
    /// `(link, target)` pairs recreated in the sandbox.
    pub links: Vec<(PathBuf, PathBuf)>,
    pub addresses: Vec<Ipv4Addr>,
    pub uid: u32,
    pub gid: u32,
    /// SELinux is on, in either mode.
    pub selinux: bool,
}

impl Host {
    #[cfg(unix)]
    pub fn current() -> Result<Self, SandboxError> {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let home =
            var("HOME").ok_or_else(|| SandboxError::Unavailable("HOME is not set".into()))?;
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        let runtime_dir =
            var("XDG_RUNTIME_DIR").unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
        let links = [
            "/bin/sh",
            "/usr/bin/env",
            "/run/current-system",
            "/etc/static",
        ]
        .iter()
        .filter_map(|link| {
            let target = std::fs::canonicalize(link).ok()?;
            target
                .starts_with("/nix/store")
                .then(|| (PathBuf::from(link), target))
        })
        .collect();
        Ok(Self {
            home,
            runtime_dir,
            links,
            addresses: host_addresses()?,
            uid,
            gid,
            selinux: Path::new("/sys/fs/selinux/enforce").exists(),
        })
    }

    #[cfg(not(unix))]
    pub fn current() -> Result<Self, SandboxError> {
        Err(SandboxError::Unavailable("Unix only".into()))
    }
}

/// The host's own non-loopback IPv4 addresses.
#[cfg(unix)]
fn host_addresses() -> Result<Vec<Ipv4Addr>, SandboxError> {
    let mut list = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return Err(SandboxError::Unavailable(format!(
            "cannot list host addresses: {}",
            io::Error::last_os_error()
        )));
    }
    let mut out = Vec::new();
    let mut next = list;
    while !next.is_null() {
        // SAFETY: `next` walks the list `getifaddrs` returned, freed only below.
        let entry = unsafe { &*next };
        next = entry.ifa_next;
        if entry.ifa_addr.is_null()
            || i32::from(unsafe { (*entry.ifa_addr).sa_family }) != libc::AF_INET
        {
            continue;
        }
        let raw = unsafe {
            (*entry.ifa_addr.cast::<libc::sockaddr_in>())
                .sin_addr
                .s_addr
        };
        let addr = Ipv4Addr::from(u32::from_be(raw));
        if !addr.is_loopback() && !out.contains(&addr) {
            out.push(addr);
        }
    }
    unsafe { libc::freeifaddrs(list) };
    Ok(out)
}

/// Domain and file label of agents in the MinOS SELinux policy (nixos/modules/selinux).
const AGENT_LABEL: &str = "system_u:system_r:agent_t";
const AGENT_DATA_LABEL: &str = "system_u:object_r:agent_data_t";

/// One agent's view of the machine.
#[derive(Debug, Clone, Default)]
pub struct Sandbox {
    /// The only directory shared with the host that the agent writes for its work.
    pub workspace: PathBuf,
    /// Private `$HOME` that keeps the agent's own state.
    pub home: PathBuf,
    /// Working directory inside the sandbox; the workspace when `None`.
    pub cwd: Option<PathBuf>,
    pub read_only: Vec<PathBuf>,
    pub read_write: Vec<PathBuf>,
    /// Host path of the agent-only `minosd` socket, bound at [`MINOSD_SOCKET`].
    pub minosd_socket: Option<PathBuf>,
    /// Host path of `uxp-mcp-bridge.mcp.sock`, bound read-only at [`MCP_BRIDGE_SOCKET`].
    pub mcp_bridge_socket: Option<PathBuf>,
    /// Names of variables of the launching process to pass on. Values never appear in argv.
    pub keep_env: Vec<OsString>,
}

impl Sandbox {
    pub fn new(workspace: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
            home: home.into(),
            ..Self::default()
        }
    }

    /// The argv that runs `program args` in this sandbox on this machine.
    pub fn command_line<S: AsRef<OsStr>>(
        &self,
        program: impl AsRef<OsStr>,
        args: impl IntoIterator<Item = S>,
    ) -> Result<Vec<OsString>, SandboxError> {
        self.command_line_with(&Tools::system()?, &Host::current()?, program, args)
    }

    /// A [`Command`] for [`Self::command_line`]. Variables set on it reach the program only
    /// if `keep_env` names them.
    pub fn command<S: AsRef<OsStr>>(
        &self,
        program: impl AsRef<OsStr>,
        args: impl IntoIterator<Item = S>,
    ) -> Result<Command, SandboxError> {
        let argv = self.command_line(program, args)?;
        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]);
        Ok(command)
    }

    pub fn command_line_with<S: AsRef<OsStr>>(
        &self,
        tools: &Tools,
        host: &Host,
        program: impl AsRef<OsStr>,
        args: impl IntoIterator<Item = S>,
    ) -> Result<Vec<OsString>, SandboxError> {
        let workspace = own_dir(host, &self.workspace)?;
        let home = own_dir(host, &self.home)?;
        let cwd = match &self.cwd {
            Some(dir) => {
                if dir.components().any(|c| matches!(c, Component::ParentDir)) {
                    return Err(SandboxError::Refused(format!(
                        "cwd '{}' must not contain '..'",
                        dir.display()
                    )));
                }
                if dir.is_absolute() {
                    if let Ok(rel) = dir
                        .strip_prefix(&self.workspace)
                        .or_else(|_| dir.strip_prefix(&workspace))
                    {
                        self.workspace.join(rel)
                    } else {
                        return Err(SandboxError::Refused(format!(
                            "cwd '{}' must stay inside the sandbox workspace '{}'",
                            dir.display(),
                            self.workspace.display()
                        )));
                    }
                } else {
                    self.workspace.join(dir)
                }
            }
            None => self.workspace.clone(),
        };

        let mut argv: Vec<OsString> = Vec::new();
        macro_rules! push {
            ($($arg:expr),+) => {{ $(argv.push(OsString::from($arg));)+ }};
        }

        push!(&tools.pasta, "--quiet", "--config-net", "--ipv4-only");
        push!("--no-copy-addrs", "--no-copy-routes");
        push!(
            "--address",
            GUEST_ADDR,
            "--netmask",
            "24",
            "--gateway",
            GATEWAY
        );
        push!("--dns-forward", DNS_FORWARD);
        push!("--map-host-loopback", "none", "--map-guest-addr", "none");
        push!("--tcp-ports", "none", "--udp-ports", "none");
        push!("--tcp-ns", "none", "--udp-ns", "none");

        // Still outside bubblewrap, with rights over the new network namespace.
        push!("--", &tools.helper, "net", "--ip", &tools.ip);
        for net in BLOCKED_NETS {
            push!("--block", net);
        }
        for addr in &host.addresses {
            push!("--block", format!("{addr}/32"));
        }
        for name in BASE_ENV
            .iter()
            .map(OsString::from)
            .chain(self.keep_env.clone())
        {
            push!("--keep", name);
        }
        let set = |key: &str, value: &OsStr| {
            let mut pair = OsString::from(format!("{key}="));
            pair.push(value);
            pair
        };
        push!("--set", set("HOME", self.home.as_os_str()));
        push!("--set", "TMPDIR=/tmp");
        push!("--set", format!("SSL_CERT_FILE={CA_BUNDLE}"));
        push!("--set", format!("NIX_SSL_CERT_FILE={CA_BUNDLE}"));
        if self.minosd_socket.is_some() {
            push!("--set", format!("MINOSD_SOCKET={MINOSD_SOCKET}"));
        }
        if self.mcp_bridge_socket.is_some() {
            push!("--set", format!("MINOS_MCP_CONNECT={MCP_BRIDGE_SOCKET}"));
        }

        push!("--", &tools.bwrap);
        push!(
            "--unshare-user",
            "--unshare-pid",
            "--unshare-ipc",
            "--unshare-uts"
        );
        push!("--unshare-cgroup", "--disable-userns", "--cap-drop", "ALL");
        push!("--uid", host.uid.to_string(), "--gid", host.gid.to_string());
        if host.selinux {
            // Whatever starts inside runs in the agent domain, and its temporary files are its own.
            label_tree(&home)?;
            label_tree(&workspace)?;
            push!(
                "--exec-label",
                AGENT_LABEL,
                "--file-label",
                AGENT_DATA_LABEL
            );
        }
        push!(
            "--die-with-parent",
            "--new-session",
            "--hostname",
            "minos-agent"
        );
        push!(
            "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--dir", MARKER
        );
        push!("--ro-bind", "/nix/store", "/nix/store");
        for (link, target) in &host.links {
            push!("--symlink", target, link);
        }
        for file in ["passwd", "group", "nsswitch.conf", "hosts", "ssl", "pki"] {
            let path = format!("/etc/{file}");
            push!("--ro-bind-try", &path, &path);
        }
        // Not /etc/resolv.conf: the host's resolver usually listens on its loopback.
        push!("--symlink", &tools.resolv_conf, "/etc/resolv.conf");
        push!("--bind", &home, &self.home);
        push!("--bind", &workspace, &self.workspace);
        for path in &self.read_write {
            push!("--bind", bindable(host, path)?, path);
        }
        for path in &self.read_only {
            push!("--ro-bind", bindable(host, path)?, path);
        }
        if let Some(socket) = &self.minosd_socket {
            // Agent-scoped sockets explicitly selected from the runtime directory.
            absolute(socket)?;
            push!("--ro-bind", socket, MINOSD_SOCKET);
        }
        if let Some(socket) = &self.mcp_bridge_socket {
            absolute(socket)?;
            push!("--ro-bind", socket, MCP_BRIDGE_SOCKET);
        }
        push!("--chdir", cwd);
        push!("--", &tools.helper, "tty", "--", program.as_ref());
        argv.extend(args.into_iter().map(|a| a.as_ref().to_os_string()));
        Ok(argv)
    }
}

/// Gives an agent's own directory the label its domain may use. New files inherit it, so a labelled
/// directory is left alone.
#[cfg(target_os = "linux")]
fn label_tree(root: &Path) -> Result<(), SandboxError> {
    use std::os::unix::ffi::OsStrExt;
    const NAME: &std::ffi::CStr = c"security.selinux";

    fn walk(path: &Path) -> io::Result<()> {
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let label = AGENT_DATA_LABEL.as_bytes();
        // SAFETY: both strings are NUL-terminated and `label` is valid for its length.
        let rc = unsafe {
            libc::lsetxattr(
                c_path.as_ptr(),
                NAME.as_ptr(),
                label.as_ptr().cast(),
                label.len(),
                0,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        if std::fs::symlink_metadata(path)?.is_dir() {
            for entry in std::fs::read_dir(path)? {
                walk(&entry?.path())?;
            }
        }
        Ok(())
    }

    let mut current = [0u8; 256];
    let c_root = std::ffi::CString::new(root.as_os_str().as_bytes())
        .map_err(|e| SandboxError::Refused(e.to_string()))?;
    // SAFETY: the buffer is valid for its length.
    let len = unsafe {
        libc::lgetxattr(
            c_root.as_ptr(),
            NAME.as_ptr(),
            current.as_mut_ptr().cast(),
            current.len(),
        )
    };
    let labelled = usize::try_from(len).is_ok_and(|n| {
        current[..n].strip_suffix(b"\0").unwrap_or(&current[..n]) == AGENT_DATA_LABEL.as_bytes()
    });
    if labelled {
        return Ok(());
    }
    walk(root)
        .map_err(|e| SandboxError::Unavailable(format!("labelling '{}': {e}", root.display())))
}

#[cfg(not(target_os = "linux"))]
fn label_tree(_root: &Path) -> Result<(), SandboxError> {
    Ok(())
}

fn absolute(path: &Path) -> Result<(), SandboxError> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(SandboxError::Refused(format!(
            "'{}' is not an absolute path",
            path.display()
        )));
    }
    Ok(())
}

/// The real path behind a bind source, refused if it would expose the home or runtime directory.
fn bindable(host: &Host, path: &Path) -> Result<PathBuf, SandboxError> {
    absolute(path)?;
    let real = std::fs::canonicalize(path)
        .map_err(|e| SandboxError::Refused(format!("'{}': {e}", path.display())))?;
    let resolved = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let runtime = resolved(&host.runtime_dir);
    if resolved(&host.home).starts_with(&real)
        || runtime.starts_with(&real)
        || real.starts_with(&runtime)
    {
        return Err(SandboxError::Refused(format!(
            "'{}' would expose the home or runtime directory",
            path.display()
        )));
    }
    Ok(real)
}

/// A workspace or state home: a real directory, never a link to somewhere else.
fn own_dir(host: &Host, path: &Path) -> Result<PathBuf, SandboxError> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(SandboxError::Refused(format!(
            "'{}' is not a directory",
            path.display()
        )));
    }
    bindable(host, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        host: Host,
        tools: Tools,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        for dir in ["user/work", "user/state", "runtime/minos-mcp"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let tool = |name: &str| PathBuf::from(format!("/nix/store/x/bin/{name}"));
        Fixture {
            host: Host {
                home: root.join("user"),
                runtime_dir: root.join("runtime"),
                links: vec![("/bin/sh".into(), "/nix/store/x/bin/sh".into())],
                addresses: vec![Ipv4Addr::new(203, 0, 113, 7)],
                uid: 1000,
                gid: 100,
                selinux: false,
            },
            tools: Tools {
                bwrap: tool("bwrap"),
                pasta: tool("pasta"),
                ip: tool("ip"),
                helper: tool("helper"),
                resolv_conf: "/nix/store/x-resolv.conf".into(),
            },
            root,
            _tmp: tmp,
        }
    }

    fn sandbox(f: &Fixture) -> Sandbox {
        Sandbox::new(f.root.join("user/work"), f.root.join("user/state"))
    }

    fn line(f: &Fixture, s: &Sandbox) -> Result<String, SandboxError> {
        let argv = s.command_line_with(&f.tools, &f.host, "agent", ["--flag"])?;
        Ok(argv
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" "))
    }

    #[test]
    fn confines_and_binds_only_what_was_asked() {
        let f = fixture();
        let mut s = sandbox(&f);
        s.minosd_socket = Some(f.root.join("runtime/minos-mcp/minosd-agent.sock"));
        s.mcp_bridge_socket = Some(f.root.join("runtime/minos-mcp/uxp-mcp-bridge.mcp.sock"));
        s.keep_env = vec!["SECRET_TOKEN".into()];
        let line = line(&f, &s).unwrap();
        for part in [
            "--map-host-loopback none",
            "--tcp-ns none --udp-ns none",
            "--block 192.168.0.0/16",
            "--block 203.0.113.7/32",
            "--keep SECRET_TOKEN",
            "--disable-userns --cap-drop ALL",
            "--die-with-parent --new-session",
            "minosd-agent.sock /run/minos/minosd.sock",
            "MINOSD_SOCKET=/run/minos/minosd.sock",
            "uxp-mcp-bridge.mcp.sock /run/minos/uxp-mcp-bridge.mcp.sock",
            "MINOS_MCP_CONNECT=/run/minos/uxp-mcp-bridge.mcp.sock",
        ] {
            assert!(line.contains(part), "missing '{part}' in: {line}");
        }
        assert!(
            line.ends_with("/nix/store/x/bin/helper tty -- agent --flag"),
            "{line}"
        );
        // The home directory itself and the runtime directory are never mounted.
        let binds: Vec<&str> = line
            .split(" --")
            .filter(|a| a.starts_with("bind ") || a.starts_with("ro-bind "))
            .collect();
        let exposes = |dir: PathBuf| {
            binds
                .iter()
                .any(|b| b.split(' ').nth(1) == Some(dir.to_str().unwrap()))
        };
        assert!(!exposes(f.root.join("user")));
        assert!(!exposes(f.root.join("runtime")));
        assert!(!exposes(f.root.join("runtime/minos-mcp")));
    }

    #[test]
    fn refuses_binds_that_expose_secrets() {
        let f = fixture();
        let refused = |s: Sandbox| matches!(line(&f, &s), Err(SandboxError::Refused(_)));
        for workspace in [
            PathBuf::from("/"),
            f.root.clone(),
            f.root.join("user"),
            f.root.join("runtime/minos-mcp"),
            f.root.join("user/work/../work"),
            f.root.join("missing"),
            "relative".into(),
        ] {
            let mut s = sandbox(&f);
            s.workspace = workspace.clone();
            assert!(refused(s), "workspace {workspace:?}");
        }
        let mut s = sandbox(&f);
        s.read_only = vec![f.root.join("runtime/minos-mcp")];
        assert!(refused(s));
        for bad_cwd in [
            PathBuf::from("/etc"),
            PathBuf::from("../secret"),
            PathBuf::from("sub/../../escape"),
            f.root.join("user"),
            f.root.join("user/work/../state"),
        ] {
            let mut s = sandbox(&f);
            s.cwd = Some(bad_cwd.clone());
            assert!(refused(s), "cwd {bad_cwd:?}");
        }
        // Absolute path equal to or inside the sandbox workspace (as used by `minosd` PTYs) is allowed.
        let mut s_ok = sandbox(&f);
        s_ok.cwd = Some(f.root.join("user/work/subdir"));
        assert!(line(&f, &s_ok).is_ok());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(f.root.join("user"), f.root.join("user/work/link")).unwrap();
            let mut s = sandbox(&f);
            s.workspace = f.root.join("user/work/link");
            assert!(refused(s), "symlinked workspace");
            let mut s = sandbox(&f);
            s.read_write = vec![f.root.join("user/work/link")];
            assert!(refused(s), "symlink to the home directory");
        }
    }

    #[test]
    fn missing_tools_are_an_error_that_is_not_not_found() {
        let err = io::Error::from(SandboxError::Unavailable("no bwrap".into()));
        assert_ne!(err.kind(), io::ErrorKind::NotFound);
    }
}
