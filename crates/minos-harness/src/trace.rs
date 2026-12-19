//! Normalized append-only JSONL session trace events and live broadcast store.

use crate::adapters::HarnessKind;
use crate::governor::ModelTier;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

/// Default capacity of the in-memory live `TraceEvent` broadcast ring per bubble.
pub const DEFAULT_BROADCAST_CAPACITY: usize = 512;

/// Normalized dotted event kind emitted by every harness adapter into `trace.jsonl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TraceEventKind {
    #[serde(rename = "turn.start")]
    TurnStart,
    #[serde(rename = "thought.delta")]
    ThoughtDelta,
    #[serde(rename = "message.delta")]
    MessageDelta,
    #[serde(rename = "tool.call")]
    ToolCall,
    #[serde(rename = "tool.result")]
    ToolResult,
    #[serde(rename = "approval.requested")]
    ApprovalRequested,
    #[serde(rename = "ui.adapted")]
    UiAdapted,
    #[serde(rename = "turn.end")]
    TurnEnd,
}

impl TraceEventKind {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::TurnStart => "turn.start",
            Self::ThoughtDelta => "thought.delta",
            Self::MessageDelta => "message.delta",
            Self::ToolCall => "tool.call",
            Self::ToolResult => "tool.result",
            Self::ApprovalRequested => "approval.requested",
            Self::UiAdapted => "ui.adapted",
            Self::TurnEnd => "turn.end",
        }
    }
}

impl fmt::Display for TraceEventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TraceEventKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "turn.start" => Ok(Self::TurnStart),
            "thought.delta" => Ok(Self::ThoughtDelta),
            "message.delta" => Ok(Self::MessageDelta),
            "tool.call" => Ok(Self::ToolCall),
            "tool.result" => Ok(Self::ToolResult),
            "approval.requested" => Ok(Self::ApprovalRequested),
            "ui.adapted" => Ok(Self::UiAdapted),
            "turn.end" => Ok(Self::TurnEnd),
            other => Err(format!("unknown trace event kind '{other}'")),
        }
    }
}

fn default_empty_object() -> Value {
    json!({})
}

/// Partial event produced by a stream parser or harness adapter prior to sequence/context stamping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceEventPatch {
    pub kind: TraceEventKind,
    pub summary: String,
    #[serde(default = "default_empty_object")]
    pub payload: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_in: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_out: Option<u64>,
}

impl TraceEventPatch {
    pub fn new(kind: TraceEventKind, summary: impl Into<String>) -> Self {
        Self {
            kind,
            summary: summary.into(),
            payload: json!({}),
            duration_ms: None,
            tokens_in: None,
            tokens_out: None,
        }
    }

    pub fn with_payload(mut self, payload: Value) -> Self {
        self.payload = payload;
        self
    }

    pub fn with_duration_ms(mut self, duration_ms: u64) -> Self {
        self.duration_ms = Some(duration_ms);
        self
    }

    pub fn with_tokens(mut self, tokens_in: Option<u64>, tokens_out: Option<u64>) -> Self {
        self.tokens_in = tokens_in;
        self.tokens_out = tokens_out;
        self
    }
}

/// Persisted JSONL trace record stored in `<bubble_dir>/trace.jsonl` and broadcast to live subscribers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceEvent {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub bubble_id: String,
    pub session_id: String,
    pub harness: HarnessKind,
    pub model_tier: ModelTier,
    pub kind: TraceEventKind,
    pub summary: String,
    pub payload: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_in: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_out: Option<u64>,
}

struct TraceState {
    next_seq: u64,
}

struct TraceStoreInner {
    bubble_id: String,
    file_path: PathBuf,
    state: Mutex<TraceState>,
    tx: broadcast::Sender<TraceEvent>,
}

/// Thread-safe append-only JSONL trace reader/writer backed by `<bubble_dir>/trace.jsonl`
/// paired with a `tokio::sync::broadcast::Sender<TraceEvent>` for real-time streaming.
#[derive(Clone)]
pub struct TraceStore {
    inner: Arc<TraceStoreInner>,
}

impl fmt::Debug for TraceStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TraceStore")
            .field("bubble_id", &self.inner.bubble_id)
            .field("file_path", &self.inner.file_path)
            .finish()
    }
}

impl TraceStore {
    /// Open (or create) `<bubble_dir>/trace.jsonl` for `bubble_id`, scanning existing records
    /// so sequence numbers resume monotonically across daemon restarts.
    pub fn open(bubble_id: impl Into<String>, bubble_dir: impl AsRef<Path>) -> io::Result<Self> {
        let bubble_id = bubble_id.into();
        let dir = bubble_dir.as_ref();
        ensure_private_dir(dir)?;

        let file_path = dir.join("trace.jsonl");
        reject_symlink(&file_path)?;

        let last_seq = if file_path.exists() {
            read_events_unlocked(&file_path)?
                .iter()
                .map(|e| e.seq)
                .max()
                .unwrap_or(0)
        } else {
            0
        };

        let (tx, _) = broadcast::channel(DEFAULT_BROADCAST_CAPACITY);

        Ok(Self {
            inner: Arc::new(TraceStoreInner {
                bubble_id,
                file_path,
                state: Mutex::new(TraceState {
                    next_seq: last_seq.saturating_add(1),
                }),
                tx,
            }),
        })
    }

    pub fn bubble_id(&self) -> &str {
        &self.inner.bubble_id
    }

    pub fn path(&self) -> &Path {
        &self.inner.file_path
    }

    /// Subscribe to live `TraceEvent` emissions from this store.
    pub fn subscribe(&self) -> broadcast::Receiver<TraceEvent> {
        self.inner.tx.subscribe()
    }

    /// Clone the underlying broadcast `Sender<TraceEvent>`.
    pub fn sender(&self) -> broadcast::Sender<TraceEvent> {
        self.inner.tx.clone()
    }

    /// Stamp `patch` with monotonic `seq` and `timestamp_ms`, persist as a JSONL line in
    /// `<bubble_dir>/trace.jsonl`, and broadcast to any active subscribers.
    pub fn append(
        &self,
        session_id: &str,
        harness: HarnessKind,
        model_tier: ModelTier,
        patch: TraceEventPatch,
    ) -> io::Result<TraceEvent> {
        let mut guard = self
            .inner
            .state
            .lock()
            .map_err(|_| io::Error::other("trace store mutex poisoned"))?;

        reject_symlink(&self.inner.file_path)?;

        let seq = guard.next_seq;
        let event = TraceEvent {
            seq,
            timestamp_ms: unix_now_ms(),
            bubble_id: self.inner.bubble_id.clone(),
            session_id: session_id.to_string(),
            harness,
            model_tier,
            kind: patch.kind,
            summary: patch.summary,
            payload: patch.payload,
            duration_ms: patch.duration_ms,
            tokens_in: patch.tokens_in,
            tokens_out: patch.tokens_out,
        };

        let encoded = serde_json::to_string(&event).map_err(io::Error::other)?;
        let mut file = open_private_append(&self.inner.file_path)?;
        writeln!(file, "{encoded}")?;
        file.flush()?;

        guard.next_seq = seq.saturating_add(1);
        drop(guard);

        let _ = self.inner.tx.send(event.clone());
        Ok(event)
    }

    /// Return the most recent `limit` trace events in chronological order (oldest -> newest).
    pub fn list_recent(&self, limit: usize) -> io::Result<Vec<TraceEvent>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let _guard = self
            .inner
            .state
            .lock()
            .map_err(|_| io::Error::other("trace store mutex poisoned"))?;

        if !self.inner.file_path.exists() {
            return Ok(Vec::new());
        }
        reject_symlink(&self.inner.file_path)?;
        let mut all = read_events_unlocked(&self.inner.file_path)?;
        if all.len() > limit {
            let drain_count = all.len() - limit;
            all.drain(0..drain_count);
        }
        Ok(all)
    }

    /// Return all persisted trace events in chronological order.
    pub fn list_all(&self) -> io::Result<Vec<TraceEvent>> {
        let _guard = self
            .inner
            .state
            .lock()
            .map_err(|_| io::Error::other("trace store mutex poisoned"))?;

        if !self.inner.file_path.exists() {
            return Ok(Vec::new());
        }
        reject_symlink(&self.inner.file_path)?;
        read_events_unlocked(&self.inner.file_path)
    }

    /// Truncate `<bubble_dir>/trace.jsonl` and reset the sequence counter to `1`.
    pub fn clear(&self) -> io::Result<()> {
        let mut guard = self
            .inner
            .state
            .lock()
            .map_err(|_| io::Error::other("trace store mutex poisoned"))?;

        if self.inner.file_path.exists() {
            reject_symlink(&self.inner.file_path)?;
            let file = open_private_truncate(&self.inner.file_path)?;
            file.sync_all()?;
        }
        guard.next_seq = 1;
        Ok(())
    }
}

pub fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub(crate) fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("path '{}' is not a real directory", dir.display()),
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                let uid = unsafe { libc::geteuid() };
                if meta.uid() != uid {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!(
                            "directory '{}' owned by uid {}, expected {uid}",
                            dir.display(),
                            meta.uid()
                        ),
                    ));
                }
                if (meta.mode() & 0o077) != 0 {
                    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            }
        }
        Err(e) => return Err(e),
    }
    uxp_mcp_bridge::control::verify_secure_dir(dir)
}

pub(crate) fn reject_symlink(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing to follow symlink '{}'", path.display()),
        )),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn open_private_append(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

pub(crate) fn open_private_truncate(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn read_events_unlocked(path: &Path) -> io::Result<Vec<TraceEvent>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut events = Vec::new();
    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ev: TraceEvent = serde_json::from_str(trimmed).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("corrupt trace.jsonl record: {e}"),
            )
        })?;
        events.push(ev);
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_event_kind_serializes_as_dotted_strings() {
        let cases = [
            (TraceEventKind::TurnStart, "\"turn.start\""),
            (TraceEventKind::ThoughtDelta, "\"thought.delta\""),
            (TraceEventKind::MessageDelta, "\"message.delta\""),
            (TraceEventKind::ToolCall, "\"tool.call\""),
            (TraceEventKind::ToolResult, "\"tool.result\""),
            (TraceEventKind::ApprovalRequested, "\"approval.requested\""),
            (TraceEventKind::UiAdapted, "\"ui.adapted\""),
            (TraceEventKind::TurnEnd, "\"turn.end\""),
        ];
        for (kind, expected_json) in cases {
            let encoded = serde_json::to_string(&kind).unwrap();
            assert_eq!(encoded, expected_json);
            let decoded: TraceEventKind = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, kind);
            assert_eq!(
                TraceEventKind::from_str(kind.as_str()).unwrap(),
                kind
            );
        }
    }

    #[tokio::test]
    async fn trace_store_persists_streams_resumes_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let bubble_dir = dir.path().join("bubble-alpha");

        let store = TraceStore::open("bubble-alpha", &bubble_dir).unwrap();
        let mut rx = store.subscribe();

        let e1 = store
            .append(
                "sess-1",
                HarnessKind::ClaudeCode,
                ModelTier::Frontier,
                TraceEventPatch::new(TraceEventKind::TurnStart, "Turn started")
                    .with_payload(json!({ "prompt": "Check inbox" })),
            )
            .unwrap();
        assert_eq!(e1.seq, 1);
        assert_eq!(e1.bubble_id, "bubble-alpha");

        let e2 = store
            .append(
                "sess-1",
                HarnessKind::ClaudeCode,
                ModelTier::Frontier,
                TraceEventPatch::new(TraceEventKind::MessageDelta, "3 unread emails"),
            )
            .unwrap();
        let e3 = store
            .append(
                "sess-1",
                HarnessKind::ClaudeCode,
                ModelTier::Frontier,
                TraceEventPatch::new(TraceEventKind::TurnEnd, "Completed")
                    .with_duration_ms(420)
                    .with_tokens(Some(128), Some(64)),
            )
            .unwrap();
        assert_eq!(e2.seq, 2);
        assert_eq!(e3.seq, 3);

        // Live subscriber receives events in order.
        assert_eq!(rx.recv().await.unwrap().seq, 1);
        assert_eq!(rx.recv().await.unwrap().seq, 2);
        let live3 = rx.recv().await.unwrap();
        assert_eq!(live3.seq, 3);
        assert_eq!(live3.tokens_in, Some(128));
        assert_eq!(live3.tokens_out, Some(64));

        // list_recent returns chronological tail.
        let recent_two = store.list_recent(2).unwrap();
        assert_eq!(recent_two.len(), 2);
        assert_eq!(recent_two[0].seq, 2);
        assert_eq!(recent_two[1].seq, 3);
        assert!(store.list_recent(0).unwrap().is_empty());

        // Re-opening store resumes monotonic seq at 4.
        let reopened = TraceStore::open("bubble-alpha", &bubble_dir).unwrap();
        let e4 = reopened
            .append(
                "sess-2",
                HarnessKind::Gemini,
                ModelTier::Fast,
                TraceEventPatch::new(TraceEventKind::TurnStart, "Follow-up turn"),
            )
            .unwrap();
        assert_eq!(e4.seq, 4);
        assert_eq!(reopened.list_recent(10).unwrap().len(), 4);

        // Clearing truncates trace.jsonl and resets seq to 1.
        reopened.clear().unwrap();
        assert!(reopened.list_recent(10).unwrap().is_empty());
        let after_clear = reopened
            .append(
                "sess-3",
                HarnessKind::Mock,
                ModelTier::Local,
                TraceEventPatch::new(TraceEventKind::TurnStart, "Fresh history"),
            )
            .unwrap();
        assert_eq!(after_clear.seq, 1);
    }
}
