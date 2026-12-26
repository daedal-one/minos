//! Holds the requests, and opens the screen when the user presses the key combination.

use crate::protocol::{
    FromCaller, FromScreen, Lines, ToCaller, User, View, Waiting, clean_phrase, send,
};
use crate::queue::Queue;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncReadExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use zbus::OwnedObjectPath;

const SCREEN_UNIT: &str = "uxp-approve-screen.service";
/// The user's accounts, as in `login.defs` on Linux (`500` on macOS). Others have nothing to approve.
#[cfg(target_os = "macos")]
const FIRST_UID: u32 = 500;
#[cfg(not(target_os = "macos"))]
const FIRST_UID: u32 = 1000;

pub struct Paths {
    pub sockets: PathBuf,
    pub state: PathBuf,
}

#[derive(Default)]
struct Inner {
    queue: Queue,
    callers: HashMap<u64, mpsc::UnboundedSender<ToCaller>>,
    /// Who was using the device when the key was pressed.
    shown: Option<User>,
    screen_connected: bool,
    notice: Option<String>,
}

pub struct Broker {
    inner: Mutex<Inner>,
    changed: watch::Sender<()>,
    state: PathBuf,
}

impl Broker {
    fn change<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> T {
        let result = f(&mut self.inner.lock().unwrap());
        self.changed.send_replace(());
        result
    }

    fn phrase_path(&self, uid: u32) -> PathBuf {
        self.state.join(format!("phrase-{uid}"))
    }

    fn phrase(&self, uid: u32) -> Option<String> {
        clean_phrase(&std::fs::read_to_string(self.phrase_path(uid)).ok()?)
    }

    /// Only if there is none yet. COSMIC does not say when it is locked, so whoever finds the
    /// device could otherwise replace it. `uxp-approve forget-phrase` makes room for a new one.
    fn set_phrase(&self, uid: u32, phrase: &str) -> io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let Some(phrase) = clean_phrase(phrase) else {
            return Ok(());
        };
        if self.phrase(uid).is_some() {
            return Ok(());
        }
        let new = self.state.join(format!("new-phrase-{uid}"));
        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&new)?;
            f.write_all(phrase.as_bytes())?;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            f.sync_all()?;
        }
        std::fs::rename(new, self.phrase_path(uid))
    }

    fn view(&self) -> View {
        let inner = self.inner.lock().unwrap();
        let Some(user) = inner.shown.clone() else {
            return View::default();
        };
        View {
            phrase: self.phrase(user.uid),
            items: inner.queue.items(user.uid),
            notice: inner.notice.clone(),
            user: Some(user),
        }
    }

    fn view_for_uid(&self, uid: u32) -> View {
        let inner = self.inner.lock().unwrap();
        View {
            phrase: self.phrase(uid),
            items: inner.queue.items(uid),
            notice: inner.notice.clone(),
            user: Some(User {
                uid,
                name: String::new(),
            }),
        }
    }

    /// The user pressed the key: remember who, for the screen that is about to open.
    fn open_for(&self, user: Option<User>) {
        self.change(|i| {
            if let Some(user) = &user {
                i.queue.opened(user.uid);
            }
            i.shown = user;
            i.notice = None;
        });
    }

    async fn caller(self: Arc<Self>, stream: UnixStream) -> io::Result<()> {
        let my_uid = unsafe { libc::geteuid() };
        let caller_uid = stream.peer_cred()?.uid();
        if my_uid < FIRST_UID && caller_uid >= FIRST_UID {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "only system services may open requests on the approval screen",
            ));
        }
        let (input, mut out) = stream.into_split();
        let mut lines = Lines::new(BufReader::new(input));
        let request = match lines.next().await {
            Ok(Some(FromCaller::Request(request))) => request,
            Ok(None) => return Ok(()),
            _ => {
                return send(
                    &mut out,
                    &ToCaller::Error {
                        message: "expected a request".into(),
                    },
                )
                .await;
            }
        };
        let uid = request.uid;
        let (tx, mut answers) = mpsc::unbounded_channel();
        let added = self.change(|i| {
            i.notice = None;
            let added = i.queue.add(request);
            if let Ok((id, _)) = added {
                i.callers.insert(id, tx);
            }
            added
        });
        let (id, timeout) = match added {
            Ok(added) => added,
            Err(e) => return send(&mut out, &ToCaller::Error { message: e.into() }).await,
        };
        tracing::info!(id, uid, "request added");
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        let outcome = loop {
            tokio::select! {
                answer = answers.recv() => {
                    let Some(answer) = answer else { break "closed" };
                    if let Err(e) = send(&mut out, &answer).await {
                        tracing::warn!(id, "caller is gone: {e}");
                        break "withdrawn";
                    }
                    if answer == ToCaller::Refused { break "refused" }
                }
                message = lines.next() => match message {
                    Ok(Some(FromCaller::Retry { message })) => self.change(|i| i.queue.retry(id, &message)),
                    Ok(Some(FromCaller::Done { message })) => {
                        self.change(|i| i.notice = Some(crate::protocol::clean(&message, 160)));
                        break "done";
                    }
                    _ => break "withdrawn",
                },
                () = &mut deadline => {
                    self.change(|i| i.queue.expire(id, Instant::now()));
                    let _ = send(&mut out, &ToCaller::Expired).await;
                    break "expired";
                }
            }
        };
        self.change(|i| {
            i.queue.remove(id);
            i.callers.remove(&id);
        });
        tracing::info!(id, uid, outcome, "request finished");
        Ok(())
    }

    async fn screen(self: Arc<Self>, stream: UnixStream) -> io::Result<()> {
        let mut changed = self.changed.subscribe();
        let taken = self.change(|i| std::mem::replace(&mut i.screen_connected, true));
        if taken {
            return Err(io::Error::other("a screen is already open"));
        }
        let result = self.serve_screen(stream, &mut changed).await;
        self.change(|i| {
            i.screen_connected = false;
            i.shown = None;
            i.notice = None;
        });
        result
    }

    async fn serve_screen(
        &self,
        stream: UnixStream,
        changed: &mut watch::Receiver<()>,
    ) -> io::Result<()> {
        let (input, mut out) = stream.into_split();
        let mut lines = Lines::new(BufReader::new(input));
        let mut sent = None;
        loop {
            changed.borrow_and_update();
            let view = self.view();
            if sent.as_ref() != Some(&view) {
                send(&mut out, &view).await?;
                sent = Some(view);
            }
            tokio::select! {
                _ = changed.changed() => {}
                message = lines.next::<FromScreen>() => match message? {
                    None => return Ok(()),
                    Some(FromScreen::SetPhrase { phrase }) => {
                        let user = self.inner.lock().unwrap().shown.clone();
                        if let Some(user) = user {
                            self.set_phrase(user.uid, &phrase)?;
                            self.change(|_| ());
                        }
                    }
                    Some(reaction) => self.change(|i| {
                        let Some(uid) = i.shown.as_ref().map(|u| u.uid) else { return };
                        if let Some((id, answer)) = i.queue.react(uid, reaction, Instant::now())
                            && let Some(caller) = i.callers.get(&id)
                        {
                            let _ = caller.send(answer);
                        }
                    }),
                }
            }
        }
    }

    /// Per-user graphical session consent agent (`SO_PEERCRED`-verified `uid`): streams only
    /// requests targeting `uid` and accepts answers/refusals strictly for `uid` in-session
    /// (used by the shared COSMIC & AgentShell GNOME-style confirmation dialog).
    async fn session(self: Arc<Self>, stream: UnixStream) -> io::Result<()> {
        let my_uid = unsafe { libc::geteuid() };
        let uid = stream.peer_cred()?.uid();
        if my_uid < FIRST_UID && uid < FIRST_UID {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "session consent socket is only for logged-in user sessions",
            ));
        }
        let mut changed = self.changed.subscribe();
        let (input, mut out) = stream.into_split();
        let mut lines = Lines::new(BufReader::new(input));
        let mut sent = None;
        loop {
            changed.borrow_and_update();
            let view = self.view_for_uid(uid);
            if sent.as_ref() != Some(&view) {
                send(&mut out, &view).await?;
                sent = Some(view);
            }
            tokio::select! {
                _ = changed.changed() => {}
                message = lines.next::<FromScreen>() => match message? {
                    None => return Ok(()),
                    Some(FromScreen::SetPhrase { .. }) => {}
                    Some(reaction) => self.change(|i| {
                        i.queue.opened(uid);
                        if let Some((id, answer)) = i.queue.react(uid, reaction, Instant::now())
                            && let Some(caller) = i.callers.get(&id)
                        {
                            let _ = caller.send(answer);
                        }
                    }),
                }
            }
        }
    }

    async fn status(self: Arc<Self>, mut stream: UnixStream) -> io::Result<()> {
        let uid = stream.peer_cred()?.uid();
        let mut changed = self.changed.subscribe();
        let mut sent: Option<Waiting> = None;
        let (mut input, mut out) = stream.split();
        let mut nothing = [0; 1];
        loop {
            changed.borrow_and_update();
            let set = self.phrase(uid).is_some();
            let now = self
                .inner
                .lock()
                .unwrap()
                .queue
                .waiting(uid, set, Instant::now());
            if sent != Some(now) {
                send(&mut out, &now).await?;
                sent = Some(now);
            }
            tokio::select! {
                _ = changed.changed() => {}
                // Nothing is expected; this notices that the other side is gone.
                _ = input.read(&mut nothing) => return Ok(()),
            }
        }
    }
}

fn listen(path: &Path, mode: u32) -> io::Result<UnixListener> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(listener)
}

/// Listens on the sockets. The group of `request.sock` is the directory's (setgid).
pub fn serve(paths: Paths) -> io::Result<Arc<Broker>> {
    // SAFETY: only sets the mask of new files.
    unsafe { libc::umask(0o077) };
    let request = listen(&paths.sockets.join("request.sock"), 0o660)?;
    let screen = listen(&paths.sockets.join("screen.sock"), 0o600)?;
    let session = listen(&paths.sockets.join("session.sock"), 0o666)?;
    let status = listen(&paths.sockets.join("status.sock"), 0o666)?;
    let broker = Arc::new(Broker {
        inner: Mutex::default(),
        changed: watch::Sender::new(()),
        state: paths.state,
    });
    accept(request, broker.clone(), 64, |b, s| b.caller(s));
    accept(screen, broker.clone(), 2, |b, s| b.screen(s));
    accept(session, broker.clone(), 16, |b, s| b.session(s));
    accept(status, broker.clone(), 64, |b, s| b.status(s));
    Ok(broker)
}

/// Handles at most `limit` connections at once, and drops the others.
fn accept<F>(
    listener: UnixListener,
    broker: Arc<Broker>,
    limit: usize,
    handle: impl Fn(Arc<Broker>, UnixStream) -> F + Send + 'static,
) where
    F: Future<Output = io::Result<()>> + Send + 'static,
{
    tokio::spawn(async move {
        let slots = Arc::new(tokio::sync::Semaphore::new(limit));
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let Ok(slot) = slots.clone().try_acquire_owned() else {
                        continue;
                    };
                    let task = handle(broker.clone(), stream);
                    tokio::spawn(async move {
                        if let Err(e) = task.await {
                            tracing::debug!("connection ended: {e}");
                        }
                        drop(slot);
                    });
                }
                Err(e) => {
                    tracing::error!("accept: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            }
        }
    });
}

/// Who is using seat0. `Err` if the approval session itself is in front.
async fn active_user(bus: &zbus::Connection) -> zbus::Result<Result<Option<User>, ()>> {
    const LOGIND: &str = "org.freedesktop.login1";
    let seat = zbus::Proxy::new(
        bus,
        LOGIND,
        "/org/freedesktop/login1/seat/seat0",
        "org.freedesktop.login1.Seat",
    )
    .await?;
    let (id, path): (String, OwnedObjectPath) = seat.get_property("ActiveSession").await?;
    if id.is_empty() {
        return Ok(Ok(None));
    }
    let session = zbus::Proxy::new(bus, LOGIND, path, "org.freedesktop.login1.Session").await?;
    let (uid, _): (u32, OwnedObjectPath) = session.get_property("User").await?;
    // SAFETY: cannot fail.
    if uid == unsafe { libc::geteuid() } {
        return Ok(Err(()));
    }
    if uid < FIRST_UID || uid == 65534 {
        return Ok(Ok(None));
    }
    Ok(Ok(Some(User {
        uid,
        name: session.get_property("Name").await?,
    })))
}

/// Opens the screen each time `logind` reports the key combination. The bus only delivers
/// signals of the real owner of the name to this proxy, so a program cannot fake one.
pub async fn watch_key(broker: &Broker) -> zbus::Result<()> {
    let bus = zbus::Connection::system().await?;
    let logind = zbus::Proxy::new(
        &bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let systemd = zbus::Proxy::new(
        &bus,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .await?;
    let mut keys = logind.receive_signal("SecureAttentionKey").await?;
    tracing::info!("listening for Ctrl+Alt+Shift+Esc");
    while let Some(signal) = keys.next().await {
        let (seat, _): (String, OwnedObjectPath) = signal.body().deserialize()?;
        if seat != "seat0" || broker.inner.lock().unwrap().screen_connected {
            continue;
        }
        match active_user(&bus).await {
            Ok(Ok(user)) => broker.open_for(user),
            Ok(Err(())) => continue,
            Err(e) => {
                // Still open: it then says that there is nothing to approve.
                tracing::warn!("cannot tell who is using the device: {e}");
                broker.open_for(None);
            }
        }
        if let Err(e) = systemd
            .call::<_, _, OwnedObjectPath>("StartUnit", &(SCREEN_UNIT, "fail"))
            .await
        {
            tracing::error!("cannot open the approval screen: {e}");
        }
    }
    Err(zbus::Error::Failure(
        "the system bus closed the connection".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Ask, Request, Secret, Status};

    struct Peer {
        lines: Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
        out: tokio::net::unix::OwnedWriteHalf,
    }
    impl Peer {
        async fn new(dir: &Path, name: &str) -> Self {
            let (input, out) = UnixStream::connect(dir.join(name))
                .await
                .unwrap()
                .into_split();
            Self {
                lines: Lines::new(BufReader::new(input)),
                out,
            }
        }
        async fn view(&mut self, want: impl Fn(&View) -> bool) -> View {
            loop {
                let view = self
                    .lines
                    .next::<View>()
                    .await
                    .unwrap()
                    .expect("screen closed");
                if want(&view) {
                    return view;
                }
            }
        }
    }

    fn start() -> (tempfile::TempDir, Arc<Broker>) {
        let dir = tempfile::Builder::new()
            .prefix("ua")
            .tempdir_in("/tmp")
            .unwrap();
        let broker = serve(Paths {
            sockets: dir.path().into(),
            state: dir.path().into(),
        })
        .unwrap();
        (dir, broker)
    }
    fn user(uid: u32) -> Option<User> {
        Some(User {
            uid,
            name: "alice".into(),
        })
    }
    fn request(uid: u32, timeout_s: Option<u64>) -> FromCaller {
        FromCaller::Request(Request {
            uid,
            title: "Add a device".into(),
            details: vec![],
            code: None,
            ask: Ask::Pin,
            hint: None,
            timeout_s,
        })
    }

    #[tokio::test]
    async fn a_wrong_pin_then_a_right_one() {
        let (dir, broker) = start();
        let mut caller = Peer::new(dir.path(), "request.sock").await;
        send(&mut caller.out, &request(1000, None)).await.unwrap();
        let mut other = Peer::new(dir.path(), "request.sock").await;
        send(&mut other.out, &request(1001, None)).await.unwrap();
        broker.open_for(user(1000));
        let mut screen = Peer::new(dir.path(), "screen.sock").await;
        let id = screen.view(|v| v.items.len() == 1).await.items[0].id;
        for pin in ["111111", "222222"] {
            send(
                &mut screen.out,
                &FromScreen::Answer {
                    id,
                    secret: Secret::new(pin.into()),
                },
            )
            .await
            .unwrap();
            let answer: ToCaller = caller.lines.next().await.unwrap().unwrap();
            assert_eq!(
                answer,
                ToCaller::Answer {
                    secret: Secret::new(pin.into())
                }
            );
            screen.view(|v| v.items[0].status == Status::Checking).await;
            if pin == "111111" {
                send(
                    &mut caller.out,
                    &FromCaller::Retry {
                        message: "Wrong PIN".into(),
                    },
                )
                .await
                .unwrap();
                screen
                    .view(|v| matches!(v.items[0].status, Status::Wrong { .. }))
                    .await;
            }
        }
        send(
            &mut caller.out,
            &FromCaller::Done {
                message: "Approved".into(),
            },
        )
        .await
        .unwrap();
        let view = screen.view(|v| v.items.is_empty()).await;
        assert_eq!(view.notice.as_deref(), Some("Approved"));
    }

    #[tokio::test]
    async fn withdrawn_refused_and_expired() {
        let (dir, broker) = start();
        broker.open_for(user(1000));
        let mut screen = Peer::new(dir.path(), "screen.sock").await;
        let mut caller = Peer::new(dir.path(), "request.sock").await;
        send(&mut caller.out, &request(1000, None)).await.unwrap();
        screen.view(|v| v.items.len() == 1).await;
        drop(caller);
        screen.view(|v| v.items.is_empty()).await;

        let mut caller = Peer::new(dir.path(), "request.sock").await;
        send(&mut caller.out, &request(1000, None)).await.unwrap();
        let id = screen.view(|v| v.items.len() == 1).await.items[0].id;
        send(&mut screen.out, &FromScreen::Refuse { id })
            .await
            .unwrap();
        assert_eq!(
            caller.lines.next::<ToCaller>().await.unwrap(),
            Some(ToCaller::Refused)
        );

        let mut caller = Peer::new(dir.path(), "request.sock").await;
        send(&mut caller.out, &request(1000, Some(0)))
            .await
            .unwrap();
        assert_eq!(
            caller.lines.next::<ToCaller>().await.unwrap(),
            Some(ToCaller::Expired)
        );
    }

    #[tokio::test]
    async fn a_phrase_is_not_replaced() {
        let (dir, broker) = start();
        for (forget, phrase, expected) in [
            (false, "blue goat", "blue goat"),
            (false, "evil goat", "blue goat"),
            (true, "red goat", "red goat"),
        ] {
            if forget {
                std::fs::remove_file(broker.phrase_path(1000)).unwrap();
            }
            broker.open_for(user(1000));
            let mut screen = Peer::new(dir.path(), "screen.sock").await;
            screen.view(|v| v.user.is_some()).await;
            send(
                &mut screen.out,
                &FromScreen::SetPhrase {
                    phrase: phrase.into(),
                },
            )
            .await
            .unwrap();
            drop(screen);
            while broker.inner.lock().unwrap().screen_connected {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert_eq!(broker.phrase(1000).as_deref(), Some(expected));
        }
        let mode = std::fs::metadata(broker.phrase_path(1000))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[tokio::test]
    async fn the_notifier_learns_only_a_number() {
        let (dir, _broker) = start();
        // SAFETY: cannot fail.
        let uid = unsafe { libc::geteuid() };
        let mut notifier = Peer::new(dir.path(), "status.sock").await;
        let first: Waiting = notifier.lines.next().await.unwrap().unwrap();
        assert_eq!(
            first,
            Waiting {
                waiting: 0,
                phrase_set: false
            }
        );
        let mut caller = Peer::new(dir.path(), "request.sock").await;
        send(&mut caller.out, &request(uid, None)).await.unwrap();
        let second: Waiting = notifier.lines.next().await.unwrap().unwrap();
        assert_eq!(second.waiting, 1);
    }

    #[tokio::test]
    async fn session_socket_delivers_and_confirms_only_peer_uid_requests() {
        let (dir, _broker) = start();
        let uid = unsafe { libc::geteuid() };
        let mut caller = Peer::new(dir.path(), "request.sock").await;
        send(
            &mut caller.out,
            &FromCaller::Request(Request {
                uid,
                title: "Allow “mac” to view this device's screen".into(),
                details: vec![],
                code: None,
                ask: Ask::Confirm,
                hint: None,
                timeout_s: None,
            }),
        )
        .await
        .unwrap();

        let mut other = Peer::new(dir.path(), "request.sock").await;
        send(&mut other.out, &request(uid + 1, None)).await.unwrap();

        let mut dialog = Peer::new(dir.path(), "session.sock").await;
        let view = dialog.view(|v| !v.items.is_empty()).await;
        assert_eq!(view.items.len(), 1);
        let id = view.items[0].id;
        assert_eq!(view.items[0].request.ask, Ask::Confirm);

        send(
            &mut dialog.out,
            &FromScreen::Answer {
                id,
                secret: Secret::new("confirm".into()),
            },
        )
        .await
        .unwrap();
        let answer: ToCaller = caller.lines.next().await.unwrap().unwrap();
        assert_eq!(
            answer,
            ToCaller::Answer {
                secret: Secret::new("confirm".into())
            }
        );
        send(
            &mut caller.out,
            &FromCaller::Done {
                message: "Approved.".into(),
            },
        )
        .await
        .unwrap();
        let cleared = dialog.view(|v| v.items.is_empty()).await;
        assert!(cleared.items.is_empty());
    }
}
