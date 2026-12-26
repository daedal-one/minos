//! Kernel command-line parsing for MinOS (`minos.gen`, `minos.cid`, `minos.state`, `minos.offline_fallback`).

use crate::{BootError, decode_hex_32, encode_hex};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_STATE_DIR: &str = "/mnt/state";
pub const PROC_CMDLINE_PATH: &str = "/proc/cmdline";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootCmdline {
    pub generation: u64,
    pub root_cid: [u8; 32],
    pub state_dir: PathBuf,
    pub offline_fallback: bool,
}

impl BootCmdline {
    pub fn root_cid_hex(&self) -> String {
        encode_hex(&self.root_cid)
    }
}

/// Read and parse `/proc/cmdline`.
pub fn parse_proc_cmdline() -> Result<BootCmdline, BootError> {
    parse_cmdline_file(Path::new(PROC_CMDLINE_PATH))
}

/// Read and parse a kernel command-line file.
pub fn parse_cmdline_file(path: &Path) -> Result<BootCmdline, BootError> {
    let content = fs::read_to_string(path).map_err(|e| BootError::io(path, e))?;
    parse_cmdline(&content)
}

/// Parse a kernel command-line string into `BootCmdline`.
pub fn parse_cmdline(input: &str) -> Result<BootCmdline, BootError> {
    let mut generation: Option<u64> = None;
    let mut root_cid: Option<[u8; 32]> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut offline_fallback: Option<bool> = None;

    for token in split_cmdline_tokens(input) {
        if let Some(val) = token.strip_prefix("minos.gen=") {
            if generation.is_some() {
                return Err(BootError::Cmdline(
                    "duplicate parameter minos.gen is forbidden".into(),
                ));
            }
            let parsed = val.parse::<u64>().map_err(|_| {
                BootError::Cmdline(format!("invalid minos.gen value {val:?}: expected unsigned integer"))
            })?;
            generation = Some(parsed);
        } else if let Some(val) = token.strip_prefix("minos.cid=") {
            if root_cid.is_some() {
                return Err(BootError::Cmdline(
                    "duplicate parameter minos.cid is forbidden".into(),
                ));
            }
            root_cid = Some(decode_hex_32(val).map_err(|e| {
                BootError::Cmdline(format!("invalid minos.cid value: {e}"))
            })?);
        } else if let Some(val) = token.strip_prefix("minos.state=") {
            if state_dir.is_some() {
                return Err(BootError::Cmdline(
                    "duplicate parameter minos.state is forbidden".into(),
                ));
            }
            if val.is_empty() {
                return Err(BootError::Cmdline("minos.state must not be empty".into()));
            }
            state_dir = Some(PathBuf::from(val));
        } else if token == "minos.offline_fallback" {
            if offline_fallback.is_some() {
                return Err(BootError::Cmdline(
                    "duplicate parameter minos.offline_fallback is forbidden".into(),
                ));
            }
            offline_fallback = Some(true);
        } else if let Some(val) = token.strip_prefix("minos.offline_fallback=") {
            if offline_fallback.is_some() {
                return Err(BootError::Cmdline(
                    "duplicate parameter minos.offline_fallback is forbidden".into(),
                ));
            }
            let parsed = match val {
                "1" | "true" | "yes" => true,
                "0" | "false" | "no" => false,
                other => {
                    return Err(BootError::Cmdline(format!(
                        "invalid minos.offline_fallback value {other:?}"
                    )));
                }
            };
            offline_fallback = Some(parsed);
        }
    }

    let generation = generation
        .ok_or_else(|| BootError::Cmdline("missing required parameter minos.gen=<u64>".into()))?;
    let root_cid = root_cid
        .ok_or_else(|| BootError::Cmdline("missing required parameter minos.cid=<64-hex>".into()))?;

    Ok(BootCmdline {
        generation,
        root_cid,
        state_dir: state_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR)),
        offline_fallback: offline_fallback.unwrap_or(false),
    })
}

fn split_cmdline_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_CID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn parses_full_cmdline() {
        let line = format!(
            "quiet splash iommu.strict=1 minos.gen=42 minos.cid={SAMPLE_CID} minos.state=/mnt/state minos.offline_fallback=1\n"
        );
        let parsed = parse_cmdline(&line).expect("should parse valid cmdline");
        assert_eq!(parsed.generation, 42);
        assert_eq!(parsed.root_cid_hex(), SAMPLE_CID);
        assert_eq!(parsed.state_dir, PathBuf::from("/mnt/state"));
        assert!(parsed.offline_fallback);
    }

    #[test]
    fn defaults_state_dir_and_offline_fallback() {
        let line = format!("minos.gen=7 minos.cid={}", SAMPLE_CID.to_uppercase());
        let parsed = parse_cmdline(&line).expect("should parse minimal cmdline");
        assert_eq!(parsed.generation, 7);
        assert_eq!(parsed.root_cid_hex(), SAMPLE_CID);
        assert_eq!(parsed.state_dir, PathBuf::from("/mnt/state"));
        assert!(!parsed.offline_fallback);
    }

    #[test]
    fn handles_quoted_state_path() {
        let line = format!(r#"minos.gen=9 minos.cid={SAMPLE_CID} minos.state="/mnt/custom state""#);
        let parsed = parse_cmdline(&line).expect("should parse quoted path");
        assert_eq!(parsed.state_dir, PathBuf::from("/mnt/custom state"));
    }

    #[test]
    fn rejects_missing_or_malformed_params() {
        assert!(parse_cmdline("quiet splash").is_err());
        assert!(parse_cmdline(&format!("minos.gen=abc minos.cid={SAMPLE_CID}")).is_err());
        assert!(parse_cmdline("minos.gen=42 minos.cid=deadbeef").is_err());
        assert!(parse_cmdline(&format!("minos.gen=42 minos.cid={SAMPLE_CID} minos.offline_fallback=maybe")).is_err());
    }

    #[test]
    fn rejects_duplicate_minos_identity_params_from_appended_addons() {
        let other_cid = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        assert!(
            parse_cmdline(&format!("minos.gen=42 minos.cid={SAMPLE_CID} minos.gen=1")).is_err()
        );
        assert!(
            parse_cmdline(&format!(
                "minos.gen=42 minos.cid={SAMPLE_CID} minos.cid={other_cid}"
            ))
            .is_err()
        );
        assert!(
            parse_cmdline(&format!(
                "minos.gen=42 minos.cid={SAMPLE_CID} minos.state=/mnt/state minos.state=/tmp/evil"
            ))
            .is_err()
        );
        assert!(
            parse_cmdline(&format!(
                "minos.gen=42 minos.cid={SAMPLE_CID} minos.offline_fallback=0 minos.offline_fallback=1"
            ))
            .is_err()
        );
    }
}
