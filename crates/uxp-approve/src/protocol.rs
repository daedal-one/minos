//! Messages on the broker's sockets: one JSON object per line.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

pub const SOCKET_DIR: &str = "/run/uxp-approve";
const MAX_LINE: u64 = 16 * 1024;

/// Something the user typed. Wiped when dropped, and never printed.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// What the user has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ask {
    /// One-click Allow / Deny confirmation in the user's graphical session dialog.
    Confirm,
    Pin,
    Passphrase,
    /// Choose a new one, typed twice.
    NewPin,
    NewPassphrase,
    /// The key service waits for a fingerprint or a security key; `hint` says what to do.
    Wait,
}

impl Ask {
    pub fn is_pin(self) -> bool {
        matches!(self, Self::Pin | Self::NewPin)
    }
    pub fn is_new(self) -> bool {
        matches!(self, Self::NewPin | Self::NewPassphrase)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detail {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// The user who has to approve.
    pub uid: u32,
    /// The operation in plain words, for example: Add "minos-tablet" to your devices.
    pub title: String,
    #[serde(default)]
    pub details: Vec<Detail>,
    /// The confirmation code to compare with the other device.
    #[serde(default)]
    pub code: Option<String>,
    pub ask: Ask,
    #[serde(default)]
    pub hint: Option<String>,
    #[serde(default)]
    pub timeout_s: Option<u64>,
}

/// Key service to broker. Closing the connection withdraws the request.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum FromCaller {
    Request(Request),
    /// The answer was wrong; ask again.
    Retry {
        message: String,
    },
    /// Finished. `message` is shown for a moment.
    Done {
        message: String,
    },
}

/// Broker to key service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ToCaller {
    Answer { secret: Secret },
    Refused,
    Expired,
    Error { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Status {
    Waiting,
    /// The key service is checking the answer.
    Checking,
    Wrong {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub request: Request,
    pub status: Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub uid: u32,
    pub name: String,
}

/// Broker to screen: everything it shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    /// Nobody at the login screen, or for system accounts.
    pub user: Option<User>,
    pub phrase: Option<String>,
    pub items: Vec<Item>,
    /// Result of the request that was just finished.
    pub notice: Option<String>,
}

/// Screen to broker.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum FromScreen {
    Answer { id: u64, secret: Secret },
    Refuse { id: u64 },
    SetPhrase { phrase: String },
}

/// Broker to the user's notifier. Any program of the user can read this.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    pub waiting: usize,
    pub phrase_set: bool,
}

pub async fn send<T: Serialize>(
    out: &mut (impl AsyncWrite + Unpin),
    message: &T,
) -> io::Result<()> {
    let mut line = Zeroizing::new(serde_json::to_vec(message)?);
    line.push(b'\n');
    out.write_all(&line).await?;
    out.flush().await
}

/// Lines of a connection. Safe to use in `select!`: a partial line is kept for the next call.
pub struct Lines<R> {
    input: R,
    partial: Zeroizing<Vec<u8>>,
}

impl<R: AsyncBufRead + Unpin> Lines<R> {
    pub fn new(input: R) -> Self {
        // Reserved, so that growing leaves no copy of a secret behind.
        Self {
            input,
            partial: Zeroizing::new(Vec::with_capacity(MAX_LINE as usize + 1)),
        }
    }

    /// The next message, or `None` at the end of the connection.
    pub async fn next<T: for<'de> Deserialize<'de>>(&mut self) -> io::Result<Option<T>> {
        let room = MAX_LINE + 1 - self.partial.len() as u64;
        (&mut self.input)
            .take(room)
            .read_until(b'\n', &mut self.partial)
            .await?;
        if self.partial.last() != Some(&b'\n') {
            if self.partial.len() as u64 > MAX_LINE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "message too long",
                ));
            }
            return Ok(None);
        }
        let parsed = serde_json::from_slice(&self.partial);
        zeroize::Zeroize::zeroize(&mut *self.partial);
        parsed.map(Some).map_err(io::Error::from)
    }
}

/// Text from other devices ends up in requests, so nothing in it may hide or reorder what the
/// user reads.
pub fn clean(text: &str, max: usize) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
                | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
    };
    let shown: String = text
        .chars()
        .map(|c| if hidden(c) { ' ' } else { c })
        .collect();
    let words = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= max {
        return words;
    }
    words.chars().take(max - 1).chain(['…']).collect()
}

impl Request {
    pub fn cleaned(mut self) -> Result<Self, &'static str> {
        self.title = clean(&self.title, 160);
        if self.title.is_empty() {
            return Err("a request needs a title");
        }
        if self.details.len() > 8 {
            return Err("too many details");
        }
        for d in &mut self.details {
            d.label = clean(&d.label, 40);
            d.value = clean(&d.value, 160);
        }
        self.code = self.code.map(|c| clean(&c, 40));
        self.hint = self.hint.map(|h| clean(&h, 160));
        Ok(self)
    }
}

/// The phrase shows the user that this is the real screen.
pub fn clean_phrase(phrase: &str) -> Option<String> {
    let phrase = clean(phrase, 60);
    (phrase.chars().count() >= 4).then_some(phrase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_nothing_from_the_user() {
        assert_eq!(
            clean("Add \u{202e}telbat\u{200b}\n now", 80),
            "Add telbat now"
        );
        assert_eq!(clean("abcdef", 4), "abc…");
        assert_eq!(clean_phrase(" a \n b "), None);
        assert_eq!(clean_phrase("blue  goat").as_deref(), Some("blue goat"));
    }

    #[test]
    fn secrets_are_not_printed() {
        let answer = FromScreen::Answer {
            id: 1,
            secret: Secret::new("123456".into()),
        };
        assert!(!format!("{answer:?}").contains("123456"));
    }

    #[tokio::test]
    async fn reads_messages_and_refuses_long_ones() {
        let mut lines = Lines::new(&b"{\"waiting\":2,\"phrase_set\":true}\n{\"wai"[..]);
        assert_eq!(lines.next::<Waiting>().await.unwrap().unwrap().waiting, 2);
        assert!(lines.next::<Waiting>().await.unwrap().is_none());
        let long = vec![b'a'; 20_000];
        assert!(Lines::new(&long[..]).next::<Waiting>().await.is_err());
    }
}
