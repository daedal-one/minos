//! The two steps of a sandbox that need code of their own.
//!
//! `net`: run by pasta inside the new network namespace. Cuts off the LAN and the host's own
//! addresses, drops every variable not named, then becomes bubblewrap, which has no rights
//! over this namespace and so cannot undo the routes.
//!
//! `tty`: run by bubblewrap inside the sandbox. Makes a terminal on stdin the controlling one.

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    match run(std::env::args_os().skip(1)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("minos-sandbox: {e}");
            std::process::ExitCode::from(126)
        }
    }
}

#[cfg(unix)]
fn run(mut args: impl Iterator<Item = std::ffi::OsString>) -> std::io::Result<()> {
    use std::ffi::OsString;
    use std::io::{Error, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let mode = args.next().unwrap_or_default();
    let (mut ip, mut blocks, mut keep, mut set) = (None, Vec::new(), Vec::new(), Vec::new());
    loop {
        let flag = args.next().ok_or_else(|| Error::other("missing '--'"))?;
        if flag == "--" {
            break;
        }
        let value = args.next().ok_or_else(|| Error::other("missing value"))?;
        match flag.to_str() {
            Some("--ip") => ip = Some(value),
            Some("--block") => blocks.push(value),
            Some("--keep") => keep.push(value),
            Some("--set") => set.push(value),
            _ => return Err(Error::other("unknown option")),
        }
    }
    let program = args.next().ok_or_else(|| Error::other("missing program"))?;
    let mut command = Command::new(&program);
    command.args(args);

    match mode.to_str() {
        Some("net") => {
            // pasta clears this on its child; without it the sandbox outlives a killed pasta.
            #[cfg(target_os = "linux")]
            if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) } != 0 {
                return Err(Error::last_os_error());
            }
            let mut routes = Vec::new();
            for net in &blocks {
                routes.extend_from_slice(b"route replace unreachable ");
                routes.extend_from_slice(net.as_bytes());
                routes.push(b'\n');
            }
            let ip = ip.ok_or_else(|| Error::other("missing --ip"))?;
            let mut child = Command::new(ip)
                .args(["-batch", "-"])
                .stdin(Stdio::piped())
                .spawn()?;
            child.stdin.take().expect("piped").write_all(&routes)?;
            if !child.wait()?.success() {
                return Err(Error::other("could not block the local network"));
            }

            command.env_clear();
            for name in keep {
                if let Some(value) = std::env::var_os(&name) {
                    command.env(name, value);
                }
            }
            for pair in set {
                let bytes = pair.as_bytes();
                let eq = bytes
                    .iter()
                    .position(|&b| b == b'=')
                    .ok_or_else(|| Error::other("--set"))?;
                command.env(
                    OsString::from(std::ffi::OsStr::from_bytes(&bytes[..eq])),
                    std::ffi::OsStr::from_bytes(&bytes[eq + 1..]),
                );
            }
            // pasta leaves SIGUSR1 blocked.
            unsafe {
                let mut none: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut none);
                libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            }
        }
        // bwrap's `--new-session` leaves its own pid 1 as the session leader, so lead one of
        // our own to get a controlling terminal. The ioctl fails harmlessly when stdin is no
        // terminal, or one that another session holds.
        Some("tty") => unsafe {
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY as _, 0 as libc::c_int);
        },
        _ => return Err(Error::other("expected 'net' or 'tty'")),
    }
    Err(command.exec())
}

#[cfg(not(unix))]
fn main() {}
