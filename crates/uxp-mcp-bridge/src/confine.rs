//! Where a tool's own command or program runs: never with more access than its caller's.
//!
//! In an agent's sandbox (the usual case: the harness starts this bridge there) it simply
//! runs. The daemon bridge has no sandbox of its caller to use, so it makes one, with a
//! scratch workspace and no view of the user's files.

use crate::providers::ProviderError;
use minos_sandbox::Sandbox;
use std::ffi::OsString;
use std::path::PathBuf;

fn scratch() -> std::io::Result<(PathBuf, PathBuf)> {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let data = var("XDG_DATA_HOME")
        .or_else(|| var("HOME").map(|h| h.join(".local/share")))
        .ok_or_else(|| std::io::Error::other("HOME is not set"))?;
    let base = data.join("minos/bridge-sandbox");
    let dirs = (base.join("workspace"), base.join("home"));
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dirs.0)?;
    builder.create(&dirs.1)?;
    Ok(dirs)
}

/// The argv running `program args` confined; `cwd` is relative to the sandbox's view, and
/// `paths` are the host files the call was authorized for.
pub(crate) fn argv(
    program: &str,
    args: &[String],
    cwd: Option<PathBuf>,
    paths: Vec<PathBuf>,
) -> Result<Vec<OsString>, ProviderError> {
    if minos_sandbox::inside() || minos_sandbox::unsandboxed() {
        return Ok(std::iter::once(program)
            .chain(args.iter().map(String::as_str))
            .map(OsString::from)
            .collect());
    }
    let (workspace, home) = scratch()?;
    let mut sandbox = Sandbox::new(workspace, home);
    sandbox.cwd = cwd;
    sandbox.read_write = paths;
    sandbox
        .command_line(program, args)
        .map_err(|e| ProviderError::Unavailable(e.to_string()))
}
