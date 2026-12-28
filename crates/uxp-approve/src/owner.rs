//! Who a managed device is assigned to, for UXP enterprise deployments.
//!
//! One JSON file, written by root. It describes the device, not a system generation, so it lives
//! outside `persist/` and a rollback does not change it.

use crate::protocol::clean;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const FILE: &str = "assigned-owner.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AssignedOwner {
    pub name: String,
    pub email: String,
    pub phone: String,
    pub organization: String,
    pub department: String,
    pub asset_tag: String,
}

/// `/mnt/state` on installed machines, `/var/lib/minos` elsewhere (VMs).
pub fn default_path() -> PathBuf {
    let state = Path::new("/mnt/state");
    if state.is_dir() {
        state.join(FILE)
    } else {
        Path::new("/var/lib/minos").join(FILE)
    }
}

impl AssignedOwner {
    /// Safe to show, and short enough for a code that a phone can read. `None` if nobody is named.
    pub fn cleaned(self) -> Option<Self> {
        let owner = Self {
            name: clean(&self.name, 60),
            email: clean(&self.email, 80),
            phone: clean(&self.phone, 32),
            organization: clean(&self.organization, 60),
            department: clean(&self.department, 40),
            asset_tag: clean(&self.asset_tag, 40),
        };
        (!owner.name.is_empty() || !owner.organization.is_empty()).then_some(owner)
    }

    pub fn load(path: &Path) -> Option<Self> {
        let raw = fs::read_to_string(path).ok()?;
        match serde_json::from_str::<Self>(&raw) {
            Ok(owner) => owner.cleaned(),
            Err(e) => {
                tracing::warn!("ignoring {}: {e}", path.display());
                None
            }
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let new = path.with_extension("json.new");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_all()?;
        fs::rename(new, path)
    }

    /// For the header, until enrollment records who manages the device.
    pub fn managed_by(&self) -> String {
        if self.organization.is_empty() {
            "Managed".into()
        } else {
            format!("Managed by {}", self.organization)
        }
    }

    /// A contact card: scanning it offers to call, write to or save the owner.
    pub fn vcard(&self, hostname: &str) -> String {
        let shown = if self.name.is_empty() {
            &self.organization
        } else {
            &self.name
        };
        let mut card = vec![
            "BEGIN:VCARD".to_string(),
            "VERSION:3.0".into(),
            format!("N:;{};;;", escape(shown)),
            format!("FN:{}", escape(shown)),
        ];
        match (self.organization.as_str(), self.department.as_str()) {
            ("", "") => {}
            (org, "") => card.push(format!("ORG:{}", escape(org))),
            (org, dep) => card.push(format!("ORG:{};{}", escape(org), escape(dep))),
        }
        if !self.email.is_empty() {
            card.push(format!("EMAIL:{}", escape(&self.email)));
        }
        if !self.phone.is_empty() {
            card.push(format!("TEL:{}", escape(&self.phone)));
        }
        let mut note = format!("Assigned owner of MinOS device {hostname}");
        if !self.asset_tag.is_empty() {
            note.push_str(&format!(", asset tag {}", self.asset_tag));
        }
        card.push(format!("NOTE:{}", escape(&note)));
        card.push("END:VCARD".into());
        card.join("\r\n") + "\r\n"
    }
}

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '\\' | ',' | ';') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> AssignedOwner {
        AssignedOwner {
            name: "Ada Example".into(),
            email: "ada@example.com".into(),
            organization: "Example; Labs, Ltd".into(),
            department: "Research".into(),
            asset_tag: "EX-0042".into(),
            ..Default::default()
        }
    }

    #[test]
    fn vcard_escapes_separators_and_leaves_out_empty_fields() {
        let card = owner().vcard("tablet");
        assert!(card.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"));
        assert!(card.contains("\r\nORG:Example\\; Labs\\, Ltd;Research\r\n"));
        assert!(card.contains("device tablet\\, asset tag EX-0042\r\n"));
        assert!(!card.contains("TEL:"));
    }

    #[test]
    fn an_owner_cannot_add_lines_to_the_card() {
        let sneaky = AssignedOwner {
            name: "Ada\r\nTEL:+1".into(),
            ..Default::default()
        };
        let card = sneaky.cleaned().unwrap().vcard("tablet");
        assert!(!card.lines().any(|l| l.starts_with("TEL")));
    }

    #[test]
    fn saves_and_loads_and_needs_somebody() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/owner.json");
        assert_eq!(AssignedOwner::load(&path), None);
        owner().save(&path).unwrap();
        assert_eq!(AssignedOwner::load(&path), Some(owner()));
        fs::write(&path, r#"{"asset_tag":"EX-1"}"#).unwrap();
        assert_eq!(AssignedOwner::load(&path), None);
    }
}
