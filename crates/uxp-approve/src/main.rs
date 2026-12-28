use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use tokio::io::BufReader;
use tokio::net::UnixStream;
use uxp_approve::broker::{Paths, serve, watch_key};
use uxp_approve::consent_agent::run_consent_agent;
use uxp_approve::diagnostics::serve_ops_daemon;
use uxp_approve::owner::{self, AssignedOwner};
use uxp_approve::protocol::{
    Ask, Detail, FromCaller, Lines, Request, SOCKET_DIR, ToCaller, Waiting, send,
};

const USAGE: &str = "\
Usage: uxp-approve <command>

  broker                 hold keyd requests, serve session.sock, and open VT12 fleet console on Ctrl+Alt+Shift+Esc
  consent-agent          run in graphical sessions (COSMIC & AgentShell) to pop up uxp-consent-dialog
  ops-daemon [--gid G]   privileged telemetry & recovery daemon for the Ctrl+Alt+Shift+Esc fleet console (root)
  notify                 fallback D-Bus session notifier when no graphical dialog agent is active
  enter-terminal N       show terminal N and lock switching (root)
  leave-terminal         unlock and return (root)
  assign-owner [--name N] [--email E] [--phone P] [--organization O] [--department D]
      [--asset-tag T]    record who this device is assigned to, shown in the fleet console (root)
  assign-owner --clear   remove that record (root)
  forget-phrase --uid N  clear legacy stored phrase for uid N (root)
  ask --uid N --title T [--detail LABEL=VALUE]... [--code C] [--hint H] [--timeout S]
      [--ask confirm|pin|passphrase|new-pin|new-passphrase|wait] [--expect SECRET]
                         send a request, to try the dialog out; prints the outcome, never what was typed";

const STATE_DIR: &str = "/var/lib/uxp-approve";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .without_time()
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("broker") => broker().await,
        Some("consent-agent") => run_consent_agent().await.map_err(Into::into),
        Some("ops-daemon") => ops_daemon(&args[1..]).await,
        Some("notify") => notify().await,
        #[cfg(target_os = "linux")]
        Some("enter-terminal") if args.len() == 2 => args[1]
            .parse()
            .map_err(Into::into)
            .and_then(|n| Ok(uxp_approve::vt::enter(n)?)),
        #[cfg(target_os = "linux")]
        Some("leave-terminal") => uxp_approve::vt::leave().map_err(Into::into),
        Some("forget-phrase") if args.len() == 3 && args[1] == "--uid" => forget_phrase(&args[2]),
        Some("assign-owner") => assign_owner(&args[1..]),
        Some("ask") => ask(&args[1..]).await,
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn broker() -> Result<()> {
    let state = std::env::var("STATE_DIRECTORY").unwrap_or_else(|_| STATE_DIR.into());
    let broker = serve(Paths {
        sockets: SOCKET_DIR.into(),
        state: state.into(),
    })?;
    Ok(watch_key(&broker).await?)
}

async fn ops_daemon(args: &[String]) -> Result<()> {
    let mut allowed_gid: Option<u32> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--gid" && i + 1 < args.len() {
            allowed_gid = Some(args[i + 1].parse()?);
            i += 2;
        } else if args[i] == "--group" && i + 1 < args.len() {
            let c_name = std::ffi::CString::new(args[i + 1].as_str())?;
            let grp = unsafe { libc::getgrnam(c_name.as_ptr()) };
            if !grp.is_null() {
                allowed_gid = Some(unsafe { (*grp).gr_gid });
            }
            i += 2;
        } else {
            return Err(USAGE.into());
        }
    }
    Ok(serve_ops_daemon(&PathBuf::from(SOCKET_DIR), allowed_gid).await?)
}

fn assign_owner(args: &[String]) -> Result<()> {
    let path = owner::default_path();
    if args == ["--clear"] {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let mut new = AssignedOwner::default();
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err(USAGE.into());
        };
        let field = match flag.as_str() {
            "--name" => &mut new.name,
            "--email" => &mut new.email,
            "--phone" => &mut new.phone,
            "--organization" => &mut new.organization,
            "--department" => &mut new.department,
            "--asset-tag" => &mut new.asset_tag,
            _ => return Err(USAGE.into()),
        };
        *field = value.clone();
    }
    let new = new.cleaned().ok_or("give at least --name or --organization")?;
    Ok(new.save(&path)?)
}

fn forget_phrase(uid: &str) -> Result<()> {
    let uid: u32 = uid.parse()?;
    Ok(std::fs::remove_file(format!("{STATE_DIR}/phrase-{uid}"))?)
}

async fn notify() -> Result<()> {
    let bus = zbus::Connection::session().await?;
    let service = zbus::Proxy::new(
        &bus,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await?;
    let show = async |replaces: u32, title: &str| {
        let hints = std::collections::HashMap::from([("urgency", zbus::Variant::U8(2))]);
        let body = "Respond in the confirmation dialog on your screen.";
        service
            .call::<_, _, u32>(
                "Notify",
                &(
                    "MinOS",
                    replaces,
                    "dialog-password-symbolic",
                    title,
                    body,
                    &[] as &[&str],
                    hints,
                    -1i32,
                ),
            )
            .await
    };
    let mut shown = 0;
    loop {
        if let Ok(stream) = UnixStream::connect(format!("{SOCKET_DIR}/status.sock")).await {
            let mut lines = Lines::new(BufReader::new(stream));
            let mut before = 0;
            while let Ok(Some(now)) = lines.next::<Waiting>().await {
                let result = if now.waiting > before {
                    show(shown, "Confirmation required")
                        .await
                        .map(|id| shown = id)
                } else if now.waiting == 0 && shown != 0 {
                    service
                        .call::<_, _, ()>("CloseNotification", &(std::mem::take(&mut shown),))
                        .await
                } else {
                    Ok(())
                };
                if let Err(e) = result {
                    tracing::warn!("cannot notify: {e}");
                }
                before = now.waiting;
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn ask(args: &[String]) -> Result<()> {
    let mut request = Request {
        uid: u32::MAX,
        title: String::new(),
        details: vec![],
        code: None,
        ask: Ask::Confirm,
        hint: None,
        timeout_s: None,
    };
    let mut expect = None;
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err(USAGE.into());
        };
        match flag.as_str() {
            "--uid" => request.uid = value.parse()?,
            "--title" => request.title = value.clone(),
            "--detail" => {
                let (label, value) = value.split_once('=').ok_or(USAGE)?;
                request.details.push(Detail {
                    label: label.into(),
                    value: value.into(),
                });
            }
            "--code" => request.code = Some(value.clone()),
            "--hint" => request.hint = Some(value.clone()),
            "--timeout" => request.timeout_s = Some(value.parse()?),
            "--ask" => request.ask = serde_json::from_value(value.as_str().into())?,
            "--expect" => expect = Some(value.clone()),
            _ => return Err(USAGE.into()),
        }
    }
    let (input, mut out) = UnixStream::connect(format!("{SOCKET_DIR}/request.sock"))
        .await?
        .into_split();
    let mut lines = Lines::new(BufReader::new(input));
    send(&mut out, &FromCaller::Request(request)).await?;
    loop {
        match lines
            .next::<ToCaller>()
            .await?
            .ok_or("the broker closed the connection")?
        {
            ToCaller::Answer { secret }
                if expect.as_deref().is_some_and(|e| e != secret.expose()) =>
            {
                println!("wrong");
                send(
                    &mut out,
                    &FromCaller::Retry {
                        message: "That was not right. Try again.".into(),
                    },
                )
                .await?;
            }
            ToCaller::Answer { .. } => {
                println!("answered");
                return Ok(send(
                    &mut out,
                    &FromCaller::Done {
                        message: "Approved".into(),
                    },
                )
                .await?);
            }
            ToCaller::Refused => return Err("refused".into()),
            ToCaller::Expired => return Err("expired".into()),
            ToCaller::Error { message } => return Err(message.into()),
        }
    }
}
