//! Persistent POSIX PTY session manager (`openpty` + `fork` + `/bin/sh`) with a 64 KiB
//! scrollback ring buffer, live broadcast output channel, `TIOCSWINSZ` resize, and
//! deterministic child PID reaping on `Drop`.

use crate::protocol::{BubbleId, PtyId, PtySessionSummary, PtySize, RoomId};
use base64::Engine;
use minos_harness::unix_now_ms;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::ffi::CString;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::broadcast;

/// Per-PTY circular output scrollback capacity (64 KiB).
pub const PTY_RING_CAPACITY_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyOutputChunk {
    pub pty_id: PtyId,
    pub room_id: RoomId,
    pub bubble_id: Option<BubbleId>,
    pub seq_bytes: u64,
    pub data: Vec<u8>,
}

impl PtyOutputChunk {
    pub fn data_b64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.data)
    }

    pub fn lossy_utf8(&self) -> String {
        String::from_utf8_lossy(&self.data).into_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyHistorySlice {
    pub pty_id: PtyId,
    pub truncated: bool,
    pub start_seq_bytes: u64,
    pub end_seq_bytes: u64,
    pub data_b64: String,
    pub text: String,
    pub alive: bool,
    pub exit_code: Option<i32>,
}

struct RingState {
    buf: VecDeque<u8>,
    write_seq_bytes: u64,
    size: PtySize,
    exit_code: Option<i32>,
    reaped: bool,
}

struct PtySessionShared {
    pty_id: PtyId,
    room_id: RoomId,
    bubble_id: Option<BubbleId>,
    title: String,
    command: Vec<String>,
    cwd: PathBuf,
    created_at_ms: u64,
    master_fd: AtomicI32,
    child_pid: i32,
    closing: AtomicBool,
    state: Mutex<RingState>,
    tx: broadcast::Sender<PtyOutputChunk>,
}

#[cfg(unix)]
impl PtySessionShared {
    fn close_master_fd(&self) {
        let fd = self.master_fd.swap(-1, Ordering::SeqCst);
        if fd >= 0 {
            unsafe {
                libc::close(fd);
            }
        }
    }

    fn poll_child_nonblocking(&self) -> (bool, Option<i32>) {
        let mut guard = self.state.lock().expect("pty ring mutex poisoned");
        if guard.reaped || self.child_pid <= 0 {
            return (false, guard.exit_code);
        }

        let mut status: libc::c_int = 0;
        let rc = unsafe { libc::waitpid(self.child_pid, &mut status, libc::WNOHANG) };
        if rc == self.child_pid {
            guard.reaped = true;
            guard.exit_code = Some(decode_wait_status(status));
            (false, guard.exit_code)
        } else if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ECHILD) {
                guard.reaped = true;
                return (false, guard.exit_code);
            }
            (true, None)
        } else {
            (true, None)
        }
    }
}

struct PtySessionHandle {
    shared: Arc<PtySessionShared>,
    reader_join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Drop for PtySessionHandle {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        {
            let already_reaped = self
                .shared
                .state
                .lock()
                .map(|g| g.reaped)
                .unwrap_or(false);

            if !already_reaped && self.shared.child_pid > 0 {
                let pid = self.shared.child_pid;
                unsafe {
                    // Signal process group first (child is session leader via setsid), then direct PID.
                    let _ = libc::kill(-pid, libc::SIGHUP);
                    let _ = libc::kill(pid, libc::SIGHUP);
                }

                let mut status: libc::c_int = 0;
                let mut reaped = false;
                for _ in 0..15 {
                    let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                    if rc == pid || rc < 0 {
                        reaped = true;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }

                if !reaped {
                    unsafe {
                        let _ = libc::kill(-pid, libc::SIGKILL);
                        let _ = libc::kill(pid, libc::SIGKILL);
                        let _ = libc::waitpid(pid, &mut status, 0);
                    }
                }

                if let Ok(mut guard) = self.shared.state.lock() {
                    guard.reaped = true;
                    guard.exit_code = Some(decode_wait_status(status));
                }
            }

            // Once the child (holding the slave PTY FD) has exited, `libc::read` on `master_fd`
            // wakes immediately with EOF/EIO; join reader thread before closing `master_fd` so
            // the file descriptor number cannot be recycled mid-read.
            if let Ok(mut jg) = self.reader_join.lock()
                && let Some(jh) = jg.take()
            {
                let _ = jh.join();
            }
            self.shared.close_master_fd();
        }
    }
}

/// Handle to a live persistent POSIX PTY session.
#[derive(Clone)]
pub struct PtySession {
    handle: Arc<PtySessionHandle>,
}

impl PtySession {
    fn inner(&self) -> &PtySessionShared {
        &self.handle.shared
    }

    pub fn pty_id(&self) -> &str {
        &self.inner().pty_id
    }

    pub fn room_id(&self) -> &str {
        &self.inner().room_id
    }

    pub fn bubble_id(&self) -> Option<&str> {
        self.inner().bubble_id.as_deref()
    }

    pub fn pid(&self) -> Option<u32> {
        if self.inner().child_pid > 0 {
            u32::try_from(self.inner().child_pid).ok()
        } else {
            None
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PtyOutputChunk> {
        self.inner().tx.subscribe()
    }

    pub fn summary(&self) -> PtySessionSummary {
        #[cfg(unix)]
        let (alive, exit_code) = self.inner().poll_child_nonblocking();
        #[cfg(not(unix))]
        let (alive, exit_code) = (false, Some(0));

        let guard = self.inner().state.lock().expect("pty ring mutex poisoned");
        PtySessionSummary {
            pty_id: self.inner().pty_id.clone(),
            room_id: self.inner().room_id.clone(),
            bubble_id: self.inner().bubble_id.clone(),
            title: self.inner().title.clone(),
            command: self.inner().command.clone(),
            cwd: self.inner().cwd.to_string_lossy().into_owned(),
            pid: self.pid(),
            alive,
            exit_code,
            size: guard.size,
            write_seq_bytes: guard.write_seq_bytes,
            scrollback_capacity_bytes: PTY_RING_CAPACITY_BYTES,
            created_at_ms: self.inner().created_at_ms,
        }
    }

    /// Write raw input bytes into the PTY master file descriptor.
    pub fn write_input(&self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        #[cfg(unix)]
        {
            let fd = self.inner().master_fd.load(Ordering::SeqCst);
            if fd < 0 {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "PTY master descriptor is closed",
                ));
            }
            let mut written = 0usize;
            while written < bytes.len() {
                let slice = &bytes[written..];
                let rc = unsafe {
                    libc::write(fd, slice.as_ptr() as *const libc::c_void, slice.len())
                };
                if rc > 0 {
                    written += rc as usize;
                } else if rc == 0 {
                    break;
                } else {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(err);
                }
            }
            Ok(written)
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "POSIX PTYs are only supported on Unix targets",
            ))
        }
    }

    /// Resize the PTY terminal window (`TIOCSWINSZ`).
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        self.resize_with_pixels(PtySize {
            cols: cols.max(1),
            rows: rows.max(1),
            pixel_width: 0,
            pixel_height: 0,
        })
    }

    pub fn resize_with_pixels(&self, size: PtySize) -> io::Result<()> {
        let clamped = PtySize {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            pixel_width: size.pixel_width,
            pixel_height: size.pixel_height,
        };
        #[cfg(unix)]
        {
            let fd = self.inner().master_fd.load(Ordering::SeqCst);
            if fd < 0 {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "PTY master descriptor is closed",
                ));
            }
            let ws = libc::winsize {
                ws_row: clamped.rows,
                ws_col: clamped.cols,
                ws_xpixel: clamped.pixel_width,
                ws_ypixel: clamped.pixel_height,
            };
            let rc = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut guard = self.inner().state.lock().expect("pty ring mutex poisoned");
            guard.size = clamped;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = clamped;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "POSIX PTYs are only supported on Unix targets",
            ))
        }
    }

    /// Read buffered output bytes from the 64 KiB ring buffer since `since_seq_bytes`.
    pub fn history(&self, since_seq_bytes: Option<u64>, max_bytes: Option<usize>) -> PtyHistorySlice {
        #[cfg(unix)]
        let (alive, exit_code) = self.inner().poll_child_nonblocking();
        #[cfg(not(unix))]
        let (alive, exit_code) = (false, Some(0));

        let guard = self.inner().state.lock().expect("pty ring mutex poisoned");
        let end_seq = guard.write_seq_bytes;
        let retained_len = guard.buf.len() as u64;
        let earliest_seq = end_seq.saturating_sub(retained_len);

        let requested_start = since_seq_bytes.unwrap_or(earliest_seq);
        let truncated = requested_start < earliest_seq;
        let actual_start = requested_start.max(earliest_seq).min(end_seq);
        let skip = (actual_start - earliest_seq) as usize;
        let cap = max_bytes.unwrap_or(PTY_RING_CAPACITY_BYTES).min(PTY_RING_CAPACITY_BYTES);

        let data: Vec<u8> = guard.buf.iter().skip(skip).take(cap).copied().collect();
        let slice_end = actual_start + (data.len() as u64);

        PtyHistorySlice {
            pty_id: self.inner().pty_id.clone(),
            truncated,
            start_seq_bytes: actual_start,
            end_seq_bytes: slice_end,
            data_b64: base64::engine::general_purpose::STANDARD.encode(&data),
            text: String::from_utf8_lossy(&data).into_owned(),
            alive,
            exit_code,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PtySpawnSpec {
    pub pty_id: PtyId,
    pub room_id: RoomId,
    pub bubble_id: Option<BubbleId>,
    pub title: String,
    pub cwd: PathBuf,
    pub command: Vec<String>,
    pub size: PtySize,
    /// Opened on behalf of an agent role.
    pub agent_owned: bool,
    /// Confinement of the shell; `cwd` is then a path inside it. Required when `agent_owned`.
    pub sandbox: Option<minos_sandbox::Sandbox>,
}

/// Multiplexed manager for all live PTY sessions inside `minosd`.
pub struct PtyManager {
    sessions: RwLock<HashMap<PtyId, PtySession>>,
    global_tx: broadcast::Sender<PtyOutputChunk>,
}

impl Default for PtyManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PtyManager {
    pub fn new() -> Self {
        let (global_tx, _) = broadcast::channel(1024);
        Self {
            sessions: RwLock::new(HashMap::new()),
            global_tx,
        }
    }

    pub fn subscribe_all(&self) -> broadcast::Receiver<PtyOutputChunk> {
        self.global_tx.subscribe()
    }

    pub fn get(&self, pty_id: &str) -> Option<PtySession> {
        self.sessions
            .read()
            .expect("pty manager lock poisoned")
            .get(pty_id)
            .cloned()
    }

    pub fn list_summaries(&self) -> Vec<PtySessionSummary> {
        let map = self.sessions.read().expect("pty manager lock poisoned");
        let mut out: Vec<PtySessionSummary> = map.values().map(PtySession::summary).collect();
        out.sort_by(|a, b| a.created_at_ms.cmp(&b.created_at_ms));
        out
    }

    pub fn close(&self, pty_id: &str) -> bool {
        self.sessions
            .write()
            .expect("pty manager lock poisoned")
            .remove(pty_id)
            .is_some()
    }

    pub fn close_for_bubble(&self, bubble_id: &str) -> Vec<PtyId> {
        let mut map = self.sessions.write().expect("pty manager lock poisoned");
        let ids: Vec<PtyId> = map
            .iter()
            .filter(|(_, s)| s.bubble_id() == Some(bubble_id))
            .map(|(k, _)| k.clone())
            .collect();
        for id in &ids {
            map.remove(id);
        }
        ids
    }

    /// Spawn a real POSIX PTY (`/bin/sh` by default) rooted in `spec.cwd` with
    /// `MINOS_BUBBLE_ID`, `MINOS_ROOM_ID`, and `TERM=xterm-256color`.
    pub fn spawn(&self, spec: PtySpawnSpec) -> io::Result<PtySession> {
        #[cfg(not(unix))]
        {
            let _ = spec;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "POSIX PTYs require a Unix OS",
            ))
        }

        #[cfg(unix)]
        {
            if spec.agent_owned && spec.sandbox.is_none() && !minos_sandbox::unsandboxed() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "agent PTY without a sandbox",
                ));
            }
            // An agent's `cwd` is its own text: never create or enter it outside the sandbox.
            if spec.sandbox.is_none() {
                std::fs::create_dir_all(&spec.cwd)?;
            }

            let cmd_vec = if spec.command.is_empty() {
                vec!["/bin/sh".to_string()]
            } else {
                spec.command.clone()
            };

            // Build sanitized child environment BEFORE fork() (zero allocation after fork).
            let mut env_map: Vec<(String, String)> = Vec::new();
            for key in ["PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "TMPDIR"] {
                if let Ok(val) = std::env::var(key)
                    && !val.contains('\0')
                {
                    env_map.push((key.to_string(), val));
                }
            }
            if !env_map.iter().any(|(k, _)| k == "PATH") {
                env_map.push((
                    "PATH".to_string(),
                    "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_string(),
                ));
            }
            env_map.push(("TERM".to_string(), "xterm-256color".to_string()));
            env_map.push(("PS1".to_string(), "$ ".to_string()));
            env_map.push(("MINOS_ROOM_ID".to_string(), spec.room_id.clone()));
            if let Some(bid) = &spec.bubble_id {
                env_map.push(("MINOS_BUBBLE_ID".to_string(), bid.clone()));
            }
            if spec.agent_owned {
                // Keeps `minosctl` in an agent's shell from picking up the UI secret.
                env_map.push(("MINOS_AGENT_PTY".to_string(), "1".to_string()));
            }

            // What is executed: the command itself, or the sandbox that runs it.
            let sandboxed = spec.sandbox.is_some();
            let (prog, argv, host_cwd) = match spec.sandbox {
                Some(mut sandbox) => {
                    sandbox.cwd = Some(spec.cwd.clone());
                    sandbox.keep_env = env_map.iter().map(|(k, _)| k.into()).collect();
                    let argv: Vec<Vec<u8>> = sandbox
                        .command_line(&cmd_vec[0], &cmd_vec[1..])?
                        .into_iter()
                        .map(std::os::unix::ffi::OsStringExt::into_vec)
                        .collect();
                    (argv[0].clone(), argv, sandbox.workspace)
                }
                None => (
                    resolve_executable(&cmd_vec[0]).into_bytes(),
                    cmd_vec.iter().map(|a| a.clone().into_bytes()).collect(),
                    spec.cwd.clone(),
                ),
            };
            let nul = |what: &str| {
                io::Error::new(io::ErrorKind::InvalidInput, format!("{what} contains NUL"))
            };
            let prog_cstr = CString::new(prog).map_err(|_| nul("command"))?;
            let arg_cstrs = argv
                .into_iter()
                .map(CString::new)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| nul("argument"))?;
            let mut argv_ptrs: Vec<*const libc::c_char> =
                arg_cstrs.iter().map(|s| s.as_ptr()).collect();
            argv_ptrs.push(std::ptr::null());
            let cwd_cstr =
                CString::new(host_cwd.as_os_str().as_encoded_bytes()).map_err(|_| nul("cwd"))?;

            let mut env_cstrs = Vec::with_capacity(env_map.len());
            for (k, v) in env_map {
                if let Ok(cs) = CString::new(format!("{k}={v}")) {
                    env_cstrs.push(cs);
                }
            }
            let mut envp_ptrs: Vec<*const libc::c_char> =
                env_cstrs.iter().map(|s| s.as_ptr()).collect();
            envp_ptrs.push(std::ptr::null());

            let clamped_size = PtySize {
                cols: spec.size.cols.max(1),
                rows: spec.size.rows.max(1),
                pixel_width: spec.size.pixel_width,
                pixel_height: spec.size.pixel_height,
            };
            let mut ws = libc::winsize {
                ws_row: clamped_size.rows,
                ws_col: clamped_size.cols,
                ws_xpixel: clamped_size.pixel_width,
                ws_ypixel: clamped_size.pixel_height,
            };

            let mut master_fd: libc::c_int = -1;
            let mut slave_fd: libc::c_int = -1;
            let rc = unsafe {
                libc::openpty(
                    &mut master_fd,
                    &mut slave_fd,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut ws,
                )
            };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }

            // Ensure master_fd is FD_CLOEXEC so concurrent spawns never leak master descriptors.
            unsafe {
                let flags = libc::fcntl(master_fd, libc::F_GETFD);
                if flags >= 0 {
                    let _ = libc::fcntl(master_fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
                }
            }

            let pid = unsafe { libc::fork() };
            if pid < 0 {
                let err = io::Error::last_os_error();
                unsafe {
                    libc::close(master_fd);
                    libc::close(slave_fd);
                }
                return Err(err);
            }

            if pid == 0 {
                // CHILD: strictly async-signal-safe syscalls ONLY between fork() and execve()!
                unsafe {
                    libc::close(master_fd);
                    let _ = libc::setsid();
                    // A sandboxed shell takes the terminal itself, from inside its own
                    // session, so that Ctrl-C and SIGHUP stay in there.
                    if !sandboxed {
                        let _ = libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0 as libc::c_int);
                    }
                    let _ = libc::dup2(slave_fd, libc::STDIN_FILENO);
                    let _ = libc::dup2(slave_fd, libc::STDOUT_FILENO);
                    let _ = libc::dup2(slave_fd, libc::STDERR_FILENO);
                    if slave_fd > libc::STDERR_FILENO {
                        libc::close(slave_fd);
                    }
                    let _ = libc::chdir(cwd_cstr.as_ptr());
                    libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                    libc::signal(libc::SIGINT, libc::SIG_DFL);
                    libc::signal(libc::SIGTERM, libc::SIG_DFL);
                    libc::execve(prog_cstr.as_ptr(), argv_ptrs.as_ptr(), envp_ptrs.as_ptr());
                    libc::_exit(127);
                }
            }

            // PARENT: close slave_fd immediately.
            unsafe {
                libc::close(slave_fd);
            }

            let (tx, _) = broadcast::channel(512);
            let shared = Arc::new(PtySessionShared {
                pty_id: spec.pty_id.clone(),
                room_id: spec.room_id,
                bubble_id: spec.bubble_id,
                title: spec.title,
                command: cmd_vec,
                cwd: spec.cwd,
                created_at_ms: unix_now_ms(),
                master_fd: AtomicI32::new(master_fd),
                child_pid: pid,
                closing: AtomicBool::new(false),
                state: Mutex::new(RingState {
                    buf: VecDeque::with_capacity(PTY_RING_CAPACITY_BYTES),
                    write_seq_bytes: 0,
                    size: clamped_size,
                    exit_code: None,
                    reaped: false,
                }),
                tx,
            });

            // Spawn dedicated OS reader thread draining `master_fd` into the 64 KiB ring buffer
            // and broadcasting `PtyOutputChunk`s. Note: reader holds `Arc<PtySessionShared>`, NOT
            // `Arc<PtySessionHandle>`, so dropping all `PtySession` handles immediately runs
            // `PtySessionHandle::drop`, terminates & reaps the child, and joins this thread.
            let reader_shared = Arc::clone(&shared);
            let global_tx = self.global_tx.clone();
            let join_handle = std::thread::Builder::new()
                .name(format!("minosd-pty-{}", spec.pty_id))
                .spawn(move || {
                    let mut scratch = [0u8; 4096];
                    loop {
                        if reader_shared.closing.load(Ordering::Relaxed) {
                            break;
                        }
                        let fd = reader_shared.master_fd.load(Ordering::SeqCst);
                        if fd < 0 {
                            break;
                        }
                        let n = unsafe {
                            libc::read(
                                fd,
                                scratch.as_mut_ptr() as *mut libc::c_void,
                                scratch.len(),
                            )
                        };
                        if n > 0 {
                            let bytes = &scratch[..(n as usize)];
                            let seq_bytes = {
                                let mut guard = reader_shared
                                    .state
                                    .lock()
                                    .expect("pty ring mutex poisoned");
                                let total_needed = guard.buf.len() + bytes.len();
                                if total_needed > PTY_RING_CAPACITY_BYTES {
                                    let drop_n = (total_needed - PTY_RING_CAPACITY_BYTES)
                                        .min(guard.buf.len());
                                    guard.buf.drain(0..drop_n);
                                }
                                let keep_slice = if bytes.len() > PTY_RING_CAPACITY_BYTES {
                                    &bytes[bytes.len() - PTY_RING_CAPACITY_BYTES..]
                                } else {
                                    bytes
                                };
                                guard.buf.extend(keep_slice.iter().copied());
                                guard.write_seq_bytes =
                                    guard.write_seq_bytes.saturating_add(bytes.len() as u64);
                                guard.write_seq_bytes
                            };

                            let chunk = PtyOutputChunk {
                                pty_id: reader_shared.pty_id.clone(),
                                room_id: reader_shared.room_id.clone(),
                                bubble_id: reader_shared.bubble_id.clone(),
                                seq_bytes,
                                data: bytes.to_vec(),
                            };
                            let _ = reader_shared.tx.send(chunk.clone());
                            let _ = global_tx.send(chunk);
                        } else if n == 0 {
                            break;
                        } else {
                            let err = io::Error::last_os_error();
                            if err.kind() == io::ErrorKind::Interrupted {
                                continue;
                            }
                            break;
                        }
                    }
                    let _ = reader_shared.poll_child_nonblocking();
                })?;

            let session = PtySession {
                handle: Arc::new(PtySessionHandle {
                    shared,
                    reader_join: Mutex::new(Some(join_handle)),
                }),
            };
            self.sessions
                .write()
                .expect("pty manager lock poisoned")
                .insert(spec.pty_id, session.clone());
            Ok(session)
        }
    }
}

#[cfg(unix)]
fn resolve_executable(cmd: &str) -> String {
    if cmd.contains('/') {
        return cmd.to_string();
    }
    if let Some(path_os) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_os) {
            let cand = dir.join(cmd);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    format!("/bin/{cmd}")
}

#[cfg(unix)]
fn decode_wait_status(status: libc::c_int) -> i32 {
    if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else if libc::WIFSIGNALED(status) {
        128 + libc::WTERMSIG(status)
    } else {
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pty_spawns_in_workspace_echoes_env_resizes_and_reaps_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let mgr = PtyManager::new();

        let session = mgr
            .spawn(PtySpawnSpec {
                agent_owned: false,
                sandbox: None,
                pty_id: "pty_test_1".to_string(),
                room_id: "workspace".to_string(),
                bubble_id: Some("email-davide".to_string()),
                title: "Bubble Shell".to_string(),
                cwd: workspace.clone(),
                command: vec!["/bin/sh".to_string()],
                size: PtySize {
                    cols: 80,
                    rows: 24,
                    pixel_width: 0,
                    pixel_height: 0,
                },
            })
            .unwrap();

        let pid = session.pid().expect("child pid present");
        let mut rx = session.subscribe();

        session.resize(132, 40).unwrap();
        assert_eq!(session.summary().size.cols, 132);
        assert_eq!(session.summary().size.rows, 40);

        session
            .write_input(
                b"printf 'MARK:%s:%s:%s\\n' \"$MINOS_ROOM_ID\" \"$MINOS_BUBBLE_ID\" \"$TERM\"\n",
            )
            .unwrap();

        let mut collected = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(std::time::Duration::from_millis(250), rx.recv()).await {
                Ok(Ok(chunk)) => {
                    collected.push_str(&chunk.lossy_utf8());
                    if collected.contains("MARK:workspace:email-davide:xterm-256color") {
                        break;
                    }
                }
                _ => {}
            }
        }
        assert!(
            collected.contains("MARK:workspace:email-davide:xterm-256color"),
            "unexpected PTY output: {collected}"
        );

        let hist = session.history(Some(0), None);
        assert!(hist.text.contains("MARK:workspace:email-davide:xterm-256color"));
        assert!(hist.end_seq_bytes > 0);

        // Close and drop all handles, then verify child PID is reaped (kill(pid, 0) == ESRCH).
        assert!(mgr.close("pty_test_1"));
        drop(session);

        #[cfg(unix)]
        {
            let mut gone = false;
            for _ in 0..30 {
                let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
                if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                    gone = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(gone, "child PID {pid} should be reaped after PTY drop");
        }
    }
}
