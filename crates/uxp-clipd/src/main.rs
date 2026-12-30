//! `uxp-clipd host|guest|emit|token` — see the crate docs in `lib.rs`.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;
use uxp_clipd::*;

const USAGE: &str = "\
usage:
  uxp-clipd host  [--listen 127.0.0.1:7390] [--token-file PATH] [--uxp-root DIR]
      Run on the macOS host. Serves the pasteboard to MinOS guests (QEMU user-net
      reaches it at 10.0.2.2). Creates ~/.config/minos/uxp-clip-token (0600) if missing.
  uxp-clipd guest [--connect 10.0.2.2:7390] [--token-file PATH] [--uxp-root /uxp]
      Run inside MinOS. Bridges the Wayland clipboard <-> host and mirrors values to
      /uxp/dev/<peer>/ipc/clip/current.txt. Token defaults to the QEMU fw_cfg blob.
  uxp-clipd token [--token-file PATH]
      Print the host token path (creating the token if needed).
  uxp-clipd emit
      Internal: invoked by `wl-paste --watch`.
";

struct Args(Vec<String>);

impl Args {
    fn opt(&self, name: &str) -> Option<String> {
        self.0
            .iter()
            .position(|a| a == name)
            .and_then(|i| self.0.get(i + 1))
            .cloned()
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
}

fn host_token_path(args: &Args) -> PathBuf {
    args.opt("--token-file")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config/minos/uxp-clip-token"))
}

fn log(msg: impl AsRef<str>) {
    eprintln!("uxp-clipd: {}", msg.as_ref());
}

fn main() {
    let args = Args(std::env::args().skip(1).collect());
    let result = match args.0.first().map(String::as_str) {
        Some("host") => run_host(&args),
        Some("guest") => run_guest(&args),
        Some("emit") => run_emit(),
        Some("token") => {
            let p = host_token_path(&args);
            load_token(std::slice::from_ref(&p), Some(&p)).map(|_| println!("{}", p.display()))
        }
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        log(format!("fatal: {e}"));
        std::process::exit(1);
    }
}

/// Shared "last value we know about" to suppress echo loops between the two sides.
#[derive(Default)]
struct Last {
    text: Mutex<Option<String>>,
    seq: AtomicU64,
}

impl Last {
    /// Returns true if `text` differs from the last known value (and records it).
    fn update(&self, text: &str) -> bool {
        let mut g = self.text.lock().unwrap();
        if g.as_deref() == Some(text) {
            return false;
        }
        *g = Some(text.to_string());
        self.seq.fetch_add(1, Ordering::SeqCst);
        true
    }

    fn get(&self) -> Option<String> {
        self.text.lock().unwrap().clone()
    }
}

// ---------------------------------------------------------------- host (macOS)

fn run_host(args: &Args) -> io::Result<()> {
    let listen: SocketAddr = args
        .opt("--listen")
        .unwrap_or_else(|| format!("127.0.0.1:{DEFAULT_PORT}"))
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("--listen: {e}")))?;
    if !listen.ip().is_loopback() && std::env::var("UXP_CLIPD_ALLOW_NONLOOPBACK").is_err() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to listen on a non-loopback address (set UXP_CLIPD_ALLOW_NONLOOPBACK=1 to override)",
        ));
    }
    let token_path = host_token_path(args);
    let token = load_token(std::slice::from_ref(&token_path), Some(&token_path))?;
    let uxp_root = args.opt("--uxp-root").map(PathBuf::from);
    let clip: Arc<dyn Clipboard> = Arc::new(PasteboardClipboard);
    let me = sanitize_peer(&hostname());

    let last = Arc::new(Last::default());
    if let Some(t) = clip.read() {
        last.update(&t);
    }
    let clients: Arc<Mutex<Vec<mpsc::Sender<String>>>> = Arc::default();

    // Poll the pasteboard (pbpaste is cheap; changeCount would need ObjC).
    {
        let (clip, last, clients) = (Arc::clone(&clip), Arc::clone(&last), Arc::clone(&clients));
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(350));
                if let Some(t) = clip.read()
                    && !t.is_empty()
                    && t.len() <= MAX_CLIP_BYTES
                    && last.update(&t)
                {
                    clients
                        .lock()
                        .unwrap()
                        .retain(|tx| tx.send(t.clone()).is_ok());
                }
            }
        });
    }

    let listener = TcpListener::bind(listen)?;
    log(format!(
        "host '{me}' listening on {listen} (token: {})",
        token_path.display()
    ));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let ctx = (
            token.clone(),
            me.clone(),
            Arc::clone(&clip),
            Arc::clone(&last),
            Arc::clone(&clients),
            uxp_root.clone(),
        );
        thread::spawn(move || {
            let peer_addr = stream.peer_addr().ok();
            if let Err(e) = serve_guest(stream, ctx) {
                log(format!("guest {peer_addr:?} disconnected: {e}"));
            }
        });
    }
    Ok(())
}

type HostCtx = (
    String,
    String,
    Arc<dyn Clipboard>,
    Arc<Last>,
    Arc<Mutex<Vec<mpsc::Sender<String>>>>,
    Option<PathBuf>,
);

fn serve_guest(
    stream: TcpStream,
    (token, me, clip, last, clients, uxp_root): HostCtx,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream.try_clone()?;
    let guest = match read_frame(&mut reader)? {
        Some(Frame::Hello {
            hello,
            token: t,
            peer,
        }) if hello == PROTO && ct_eq(t.as_bytes(), token.as_bytes()) => sanitize_peer(&peer),
        _ => {
            thread::sleep(Duration::from_millis(500)); // slow down guessing
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bad hello/token",
            ));
        }
    };
    stream.set_read_timeout(None)?;
    write_frame(
        &mut writer,
        &Frame::Welcome {
            welcome: PROTO.into(),
            peer: me,
        },
    )?;
    log(format!("guest '{guest}' connected"));

    // Push the current host clipboard immediately so Cmd+C on the Mac -> Ctrl+V in the VM.
    let (tx, rx) = mpsc::channel::<String>();
    if let Some(t) = last.get() {
        let _ = tx.send(t);
    }
    clients.lock().unwrap().push(tx);
    {
        let mut w = writer.try_clone()?;
        let last = Arc::clone(&last);
        thread::spawn(move || {
            for text in rx {
                let seq = last.seq.load(Ordering::SeqCst);
                if write_frame(
                    &mut w,
                    &Frame::Clip {
                        clip: ClipValue { text, seq },
                    },
                )
                .is_err()
                {
                    break;
                }
            }
        });
    }

    while let Some(frame) = read_frame(&mut reader)? {
        if let Frame::Clip { clip: v } = frame
            && v.text.len() <= MAX_CLIP_BYTES
            && last.update(&v.text)
        {
            clip.write(&v.text)?;
            if let Some(root) = &uxp_root {
                mirror_to_uxp(root, &guest, &v.text);
            }
        }
    }
    let _ = writer.shutdown(std::net::Shutdown::Both);
    Ok(())
}

// ---------------------------------------------------------------- guest (MinOS)

fn guest_token(args: &Args) -> io::Result<String> {
    let mut candidates = Vec::new();
    if let Some(p) = args.opt("--token-file") {
        candidates.push(PathBuf::from(p));
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        candidates.push(PathBuf::from(dir).join("minos/uxp-clip-token"));
    }
    candidates.push(PathBuf::from("/run/minos/uxp-clip-token"));
    candidates.push(home().join(".config/minos/uxp-clip-token"));
    candidates.push(PathBuf::from(FW_CFG_TOKEN));
    load_token(&candidates, None)
}

/// systemd user services may start before the compositor's env is imported: find the
/// Wayland socket ourselves so `wl-paste`/`wl-copy` can connect.
fn ensure_wayland_display() {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return;
    }
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut socks: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock"))
        .collect();
    socks.sort();
    if let Some(s) = socks.first() {
        log(format!("WAYLAND_DISPLAY unset; using {s}"));
        // SAFETY: called before any thread is spawned.
        unsafe { std::env::set_var("WAYLAND_DISPLAY", s) };
    }
}

fn run_guest(args: &Args) -> io::Result<()> {
    ensure_wayland_display();
    let addr = args
        .opt("--connect")
        .unwrap_or_else(|| format!("10.0.2.2:{DEFAULT_PORT}"));
    let uxp_root = PathBuf::from(args.opt("--uxp-root").unwrap_or_else(|| "/uxp".into()));
    let clip: Arc<dyn Clipboard> = Arc::new(WaylandClipboard);
    let me = hostname();
    let last = Arc::new(Last::default());

    // Local changes from `wl-paste --watch uxp-clipd emit` land on this channel.
    let (local_tx, local_rx) = mpsc::channel::<String>();
    spawn_wayland_watch(local_tx)?;
    let local_rx = Arc::new(Mutex::new(local_rx));

    let mut backoff = Duration::from_secs(1);
    loop {
        // Re-read each attempt: the token may appear after boot (fw_cfg copy service).
        let res = guest_token(args).and_then(|token| {
            guest_session(&addr, &token, &me, &clip, &last, &local_rx, &uxp_root)
        });
        match res {
            Ok(()) => {
                log("host closed the session; reconnecting");
                backoff = Duration::from_secs(1);
            }
            Err(e) => log(format!(
                "session to {addr} failed: {e}; retry in {backoff:?}"
            )),
        }
        thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

fn spawn_wayland_watch(tx: mpsc::Sender<String>) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    thread::spawn(move || {
        loop {
            let child = Command::new("wl-paste")
                .args(["--type", "text/plain;charset=utf-8", "--watch"])
                .arg(&exe)
                .arg("emit")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn();
            match child {
                Ok(mut child) => {
                    if let Some(out) = child.stdout.take() {
                        for line in BufReader::new(out).lines().map_while(Result::ok) {
                            if let Some(t) = watch_record::decode(&line)
                                && tx.send(t).is_err()
                            {
                                return;
                            }
                        }
                    }
                    let _ = child.wait();
                }
                Err(e) => log(format!("wl-paste --watch unavailable: {e}")),
            }
            // No compositor yet, or it restarted: try again.
            thread::sleep(Duration::from_secs(3));
        }
    });
    Ok(())
}

fn guest_session(
    addr: &str,
    token: &str,
    me: &str,
    clip: &Arc<dyn Clipboard>,
    last: &Arc<Last>,
    local_rx: &Arc<Mutex<mpsc::Receiver<String>>>,
    uxp_root: &Path,
) -> io::Result<()> {
    let sock: SocketAddr = addr
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("{addr}: {e}")))?;
    let stream = TcpStream::connect_timeout(&sock, Duration::from_secs(5))?;
    stream.set_nodelay(true)?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream.try_clone()?);
    write_frame(
        &mut writer,
        &Frame::Hello {
            hello: PROTO.into(),
            token: token.into(),
            peer: me.into(),
        },
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let host_peer = match read_frame(&mut reader)? {
        Some(Frame::Welcome { welcome, peer }) if welcome == PROTO => sanitize_peer(&peer),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "host rejected hello",
            ));
        }
    };
    stream.set_read_timeout(None)?;
    log(format!("connected to host '{host_peer}' at {addr}"));

    // Local -> host. Stop when the session ends (shutdown makes the send fail).
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sender = {
        let (last, local_rx, done) = (Arc::clone(last), Arc::clone(local_rx), Arc::clone(&done));
        let uxp_root = uxp_root.to_path_buf();
        thread::spawn(move || {
            let rx = local_rx.lock().unwrap();
            while !done.load(Ordering::SeqCst) {
                let Ok(text) = rx.recv_timeout(Duration::from_millis(500)) else {
                    continue;
                };
                if text.is_empty() || text.len() > MAX_CLIP_BYTES || !last.update(&text) {
                    continue;
                }
                mirror_to_uxp(&uxp_root, "local", &text);
                let seq = last.seq.load(Ordering::SeqCst);
                if write_frame(
                    &mut writer,
                    &Frame::Clip {
                        clip: ClipValue { text, seq },
                    },
                )
                .is_err()
                {
                    break;
                }
            }
        })
    };

    // Host -> local.
    let result = (|| {
        while let Some(frame) = read_frame(&mut reader)? {
            if let Frame::Clip { clip: v } = frame
                && v.text.len() <= MAX_CLIP_BYTES
                && last.update(&v.text)
            {
                clip.write(&v.text)?;
                mirror_to_uxp(uxp_root, &host_peer, &v.text);
            }
        }
        Ok(())
    })();
    done.store(true, Ordering::SeqCst);
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = sender.join();
    result
}

/// `wl-paste --watch uxp-clipd emit`: one hex record per clipboard change on stdout.
fn run_emit() -> io::Result<()> {
    let mut buf = Vec::new();
    io::stdin()
        .take(MAX_CLIP_BYTES as u64 + 1)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_CLIP_BYTES {
        return Ok(());
    }
    let Ok(text) = String::from_utf8(buf) else {
        return Ok(());
    };
    let mut out = io::stdout().lock();
    writeln!(out, "{}", watch_record::encode(&text))?;
    out.flush()
}
