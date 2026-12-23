use std::process::ExitCode;
use std::time::Duration;
use tokio::io::BufReader;
use tokio::net::UnixStream;
use uxp_approve::broker::{Paths, serve, watch_key};
use uxp_approve::protocol::{
    Ask, Detail, FromCaller, Lines, Request, SOCKET_DIR, ToCaller, Waiting, send,
};

const USAGE: &str = "\
Usage: uxp-approve <command>

  broker                 hold requests and open the screen on Ctrl+Alt+Shift+Esc
  notify                 tell the user in their session that something is waiting
  enter-terminal N       show terminal N and lock switching (root)
  leave-terminal         unlock and return (root)
  forget-phrase --uid N  let the user choose a new phrase, the next time the screen opens (root)
  ask --uid N --title T [--detail LABEL=VALUE]... [--code C] [--hint H] [--timeout S]
      [--ask pin|passphrase|new-pin|new-passphrase|wait] [--expect SECRET]
                         send a request, to try the screen out; prints the outcome, never
                         what was typed. With --expect, other answers count as wrong";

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
        Some("notify") => notify().await,
        #[cfg(target_os = "linux")]
        Some("enter-terminal") if args.len() == 2 => args[1]
            .parse()
            .map_err(Into::into)
            .and_then(|n| Ok(uxp_approve::vt::enter(n)?)),
        #[cfg(target_os = "linux")]
        Some("leave-terminal") => uxp_approve::vt::leave().map_err(Into::into),
        Some("forget-phrase") if args.len() == 3 && args[1] == "--uid" => forget_phrase(&args[2]),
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
    let show = async |replaces: u32, title: &str, critical: bool| {
        let hints = std::collections::HashMap::from([(
            "urgency",
            zbus::Variant::U8(if critical { 2 } else { 1 }),
        )]);
        let body = "Press Ctrl+Alt+Shift+Esc to open the approval screen.";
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
    let mut suggested = false;
    loop {
        if let Ok(stream) = UnixStream::connect(format!("{SOCKET_DIR}/status.sock")).await {
            let mut lines = Lines::new(BufReader::new(stream));
            let mut before = 0;
            while let Ok(Some(now)) = lines.next::<Waiting>().await {
                let result = if now.waiting > before {
                    show(shown, "Something is waiting for your approval", true)
                        .await
                        .map(|id| shown = id)
                } else if now.waiting == 0 && shown != 0 {
                    service
                        .call::<_, _, ()>("CloseNotification", &(std::mem::take(&mut shown),))
                        .await
                } else if !now.phrase_set && !suggested {
                    suggested = true;
                    show(0, "Choose your approval phrase", false)
                        .await
                        .map(|_| ())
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
        ask: Ask::Pin,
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
