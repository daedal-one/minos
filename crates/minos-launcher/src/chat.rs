//! Persistent multi-turn conversation store for the MinOS Assistant right-side overlay drawer.
//!
//! Stored user-privately (`0600`) at `~/.local/share/minos/chats.json`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    User,
    Assistant,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatEntry {
    pub role: ChatRole,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_badge: Option<String>,
    pub timestamp_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub updated_at_unix: u64,
    pub entries: Vec<ChatEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatStore {
    pub conversations: Vec<Conversation>,
    pub active_id: Option<String>,
}

impl ChatStore {
    pub fn default_path() -> PathBuf {
        let base = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
                PathBuf::from(home).join(".local/share")
            });
        base.join("minos/chats.json")
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    pub fn start_new(&mut self, first_prompt: &str) -> String {
        let now = unix_now();
        let id = format!("chat-{now}-{}", self.conversations.len() + 1);
        let title = make_title(first_prompt);
        self.conversations.insert(
            0,
            Conversation {
                id: id.clone(),
                title,
                updated_at_unix: now,
                entries: Vec::new(),
            },
        );
        self.active_id = Some(id.clone());
        id
    }

    pub fn ensure_active(&mut self, fallback_title: &str) -> &mut Conversation {
        if let Some(ref id) = self.active_id {
            if let Some(pos) = self.conversations.iter().position(|c| &c.id == id) {
                return &mut self.conversations[pos];
            }
        }
        let id = self.start_new(fallback_title);
        let pos = self
            .conversations
            .iter()
            .position(|c| c.id == id)
            .expect("just inserted");
        &mut self.conversations[pos]
    }

    pub fn active(&self) -> Option<&Conversation> {
        let id = self.active_id.as_ref()?;
        self.conversations.iter().find(|c| &c.id == id)
    }

    pub fn select(&mut self, id: &str) {
        if self.conversations.iter().any(|c| c.id == id) {
            self.active_id = Some(id.to_string());
        }
    }

    pub fn delete(&mut self, id: &str) {
        self.conversations.retain(|c| c.id != id);
        if self.active_id.as_deref() == Some(id) {
            self.active_id = self.conversations.first().map(|c| c.id.clone());
        }
    }

    pub fn push_entry(
        &mut self,
        role: ChatRole,
        text: impl Into<String>,
        tool_badge: Option<String>,
    ) {
        let text = text.into();
        let now = unix_now();
        let conv = self.ensure_active(&text);
        if conv.entries.is_empty() && role == ChatRole::User {
            conv.title = make_title(&text);
        }
        conv.updated_at_unix = now;
        conv.entries.push(ChatEntry {
            role,
            text,
            tool_badge,
            timestamp_unix: now,
        });
    }

    /// Format the last `max_entries` turns of the active conversation as compact context
    /// so follow-up questions work naturally across all LLM providers.
    pub fn recent_context(&self, max_entries: usize) -> Option<String> {
        let conv = self.active()?;
        if conv.entries.is_empty() {
            return None;
        }
        let start = conv.entries.len().saturating_sub(max_entries);
        let mut out = String::from("Recent conversation context:\n");
        for e in &conv.entries[start..] {
            let speaker = match e.role {
                ChatRole::User => "User",
                ChatRole::Assistant => "MinOS",
                ChatRole::Error => "Error",
            };
            out.push_str(&format!("{speaker}: {}\n", e.text));
        }
        Some(out)
    }
}

fn make_title(prompt: &str) -> String {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return "New conversation".into();
    }
    let mut chars = trimmed.chars();
    let taken: String = chars.by_ref().take(42).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_store_persists_switches_and_deletes_conversations() {
        let tmp = std::env::temp_dir().join(format!("minos-chats-{}.json", std::process::id()));
        let mut store = ChatStore::default();
        let id1 = store.start_new("What installed apps do we have?");
        store.push_entry(ChatRole::User, "What installed apps do we have?", None);
        store.push_entry(
            ChatRole::Assistant,
            "PhotoCraft, PdfCraft, Terminal.",
            Some("sys.apps.list (@local)".into()),
        );
        let id2 = store.start_new("Check @builder status");
        store.push_entry(ChatRole::User, "Check @builder status", None);

        store.save_to(&tmp).unwrap();
        let mut loaded = ChatStore::load_from(&tmp);
        assert_eq!(loaded.conversations.len(), 2);
        assert_eq!(loaded.active_id.as_deref(), Some(id2.as_str()));

        loaded.select(&id1);
        assert!(loaded.recent_context(4).unwrap().contains("PhotoCraft"));

        loaded.delete(&id1);
        assert_eq!(loaded.conversations.len(), 1);
        assert_eq!(loaded.active_id.as_deref(), Some(id2.as_str()));
        let _ = fs::remove_file(&tmp);
    }
}
