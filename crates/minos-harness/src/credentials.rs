//! The one place a harness gets its model credential from, so that a key broker can replace
//! it. Each harness sees only its own file; nothing else of the user's is shared.
//!
//! `~/.config/minos/agent-credentials/<harness>.env`, mode `0600`, `NAME=value` per line, for
//! keys and long-lived tokens (`ANTHROPIC_API_KEY`, `CLAUDE_CODE_OAUTH_TOKEN`, ...).

use crate::adapters::HarnessKind;
use std::io;
use std::path::PathBuf;

pub(crate) fn for_harness(kind: HarnessKind) -> io::Result<Vec<(String, String)>> {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let Some(config) = var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    else {
        return Ok(Vec::new());
    };
    let path = config.join(format!("minos/agent-credentials/{}.env", kind.as_str()));
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(&path)?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("'{}' must have mode 0600", path.display()),
            ));
        }
    }
    Ok(parse(&raw))
}

/// Variables that would change how the sandbox or the harness is loaded are ignored.
fn parse(raw: &str) -> Vec<(String, String)> {
    raw.lines()
        .filter_map(|line| line.trim().split_once('='))
        .filter(|(name, _)| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && !["PATH", "HOME"].contains(name)
                && !name.starts_with("LD_")
                && !name.starts_with("MINOS")
        })
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_keys_and_ignores_loader_and_minos_variables() {
        let parsed = parse(
            "# comment\nANTHROPIC_API_KEY=sk=1\nLD_PRELOAD=/x\nPATH=/x\nMINOS_AGENT_TOKEN=t\nbad=1\n",
        );
        assert_eq!(
            parsed,
            [("ANTHROPIC_API_KEY".to_string(), "sk=1".to_string())]
        );
    }
}
