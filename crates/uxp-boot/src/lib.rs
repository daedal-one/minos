//! MinOS bare-metal boot verification, atomic OS staging, and verified store mounting.

pub mod bless;
pub mod cas_fuse;
pub mod cmdline;
pub mod erofs;
pub mod ext;
pub mod firstboot;
pub mod initrd;
pub mod install;
pub mod kargs;
pub mod machine;
pub mod patch;
pub mod persist;
pub mod release;
pub mod repo;
pub mod repositories;
pub mod secure_boot;
pub mod stage;
pub mod tpm_seal;

use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error)]
pub enum BootError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid kernel command line: {0}")]
    Cmdline(String),

    #[error("invalid release statement: {0}")]
    ReleaseFormat(String),

    #[error("invalid publisher signing key: {0}")]
    InvalidPublicKey(String),

    #[error("release signature verification failed")]
    InvalidSignature,

    #[error("OS image integrity mismatch for candidate boot image")]
    UkiHashMismatch,

    #[error("rollback protection rejected generation {generation} (minimum required > {watermark})")]
    RollbackRejected { generation: u64, watermark: u64 },

    #[error("generation {generation} is not locally pinned for offline fallback")]
    UnpinnedFallback { generation: u64 },

    #[error("generation {generation} cannot be blessed because it is not admitted")]
    NotAdmitted { generation: u64 },

    #[error("corrupted store object {cid}: integrity check failed")]
    IntegrityMismatch { cid: String },

    #[error("command execution failed: {0}")]
    Command(String),
}

impl BootError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

/// Encode bytes as lowercase hexadecimal.
pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Decode a 64-character hex string into a 32-byte digest.
pub fn decode_hex_32(s: &str) -> Result<[u8; 32], BootError> {
    let s = s.trim();
    if s.len() != 64 {
        return Err(BootError::Cmdline(format!(
            "expected 64 hex characters, got {}",
            s.len()
        )));
    }
    let mut out = [0u8; 32];
    let bytes = s.as_bytes();
    for i in 0..32 {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, BootError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(BootError::Cmdline(format!(
            "invalid hex character {:?}",
            b as char
        ))),
    }
}

/// Serde adapter for 32-byte digests: serializes as 64-char lowercase hex,
/// deserializes from either 64-char hex or a 32-byte array.
pub mod hex32_serde {
    use super::{decode_hex_32, encode_hex};
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S: Serializer>(val: &[u8; 32], ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(&encode_hex(val))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<[u8; 32], D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum HexOrBytes {
            Str(String),
            Bytes(Vec<u8>),
        }
        match HexOrBytes::deserialize(de)? {
            HexOrBytes::Str(s) => decode_hex_32(&s).map_err(de::Error::custom),
            HexOrBytes::Bytes(b) => b
                .try_into()
                .map_err(|_| de::Error::custom("expected 32-byte digest")),
        }
    }
}

/// Serde adapter for optional 32-byte digests.
pub mod opt_hex32_serde {
    use super::{decode_hex_32, encode_hex};
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S: Serializer>(val: &Option<[u8; 32]>, ser: S) -> Result<S::Ok, S::Error> {
        match val {
            Some(d) => ser.serialize_some(&encode_hex(d)),
            None => ser.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Option<[u8; 32]>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum HexOrBytes {
            Str(String),
            Bytes(Vec<u8>),
        }
        match Option::<HexOrBytes>::deserialize(de)? {
            None => Ok(None),
            Some(HexOrBytes::Str(s)) => decode_hex_32(&s).map(Some).map_err(de::Error::custom),
            Some(HexOrBytes::Bytes(b)) => b
                .try_into()
                .map(Some)
                .map_err(|_| de::Error::custom("expected 32-byte digest")),
        }
    }
}

/// Fsync a directory entry table to ensure renames/unlinks are durable.
pub fn sync_dir(dir: &Path) -> Result<(), BootError> {
    let f = File::open(dir).map_err(|e| BootError::io(dir, e))?;
    if let Err(e) = f.sync_all() {
        // Some virtual/synthetic filesystems do not support fsync on directories.
        if e.raw_os_error() != Some(libc::EINVAL) {
            return Err(BootError::io(dir, e));
        }
    }
    Ok(())
}

/// Atomically write bytes to `target` via sibling temp file + `sync_all` + `rename` + `sync_dir`.
pub fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> Result<(), BootError> {
    atomic_write_bytes_inner(target, bytes, false, true)
}

/// Atomically write bytes to `target` via sibling temp file + `rename`, deferring durability to a
/// batch `sync_filesystem()` call (used for bulk CAS blob hydration).
pub fn atomic_write_bytes_unsynced(target: &Path, bytes: &[u8]) -> Result<(), BootError> {
    atomic_write_bytes_inner(target, bytes, false, false)
}

/// Atomically write secret/private bytes to `target` with `0600` file permissions from creation
/// (no `0644` -> `chmod 0600` race window) and `0700` for any newly created parent directories.
pub fn atomic_write_private_bytes(target: &Path, bytes: &[u8]) -> Result<(), BootError> {
    atomic_write_bytes_inner(target, bytes, true, true)
}

/// Flush all dirty data and metadata on the filesystem containing `path`.
pub fn sync_filesystem(path: &Path) -> Result<(), BootError> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        let f = fs::File::open(path).map_err(|e| BootError::io(path, e))?;
        // SAFETY: `f.as_raw_fd()` is a valid open file descriptor for the duration of this call.
        let rc = unsafe { libc::syncfs(f.as_raw_fd()) };
        if rc != 0 {
            return Err(BootError::io(path, std::io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        sync_dir(path)
    }
}

fn atomic_write_bytes_inner(
    target: &Path,
    bytes: &[u8],
    private: bool,
    sync: bool,
) -> Result<(), BootError> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if private {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .map_err(|e| BootError::io(parent, e))?;
        }
        #[cfg(not(unix))]
        fs::create_dir_all(parent).map_err(|e| BootError::io(parent, e))?;
    } else if !parent.exists() {
        fs::create_dir_all(parent).map_err(|e| BootError::io(parent, e))?;
    }

    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));

    let write_res: Result<(), BootError> = (|| {
        let mut opts = OpenOptions::new();
        opts.write(true);
        if private {
            opts.create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
        } else {
            opts.create(true).truncate(true);
        }
        let mut file = opts.open(&tmp_path).map_err(|e| BootError::io(&tmp_path, e))?;
        file.write_all(bytes)
            .map_err(|e| BootError::io(&tmp_path, e))?;
        if sync {
            file.sync_all().map_err(|e| BootError::io(&tmp_path, e))?;
        }
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    if let Err(e) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(BootError::io(target, e));
    }
    if sync {
        sync_dir(parent)?;
    }
    Ok(())
}

/// Atomically serialize JSON and persist via `atomic_write_bytes`.
pub fn atomic_write_json<T: Serialize>(target: &Path, value: &T) -> Result<(), BootError> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| BootError::ReleaseFormat(format!("JSON serialization failed: {e}")))?;
    bytes.push(b'\n');
    atomic_write_bytes(target, &bytes)
}

/// Atomically serialize JSON and persist via `atomic_write_private_bytes` (`0600`).
pub fn atomic_write_private_json<T: Serialize>(target: &Path, value: &T) -> Result<(), BootError> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| BootError::ReleaseFormat(format!("JSON serialization failed: {e}")))?;
    bytes.push(b'\n');
    atomic_write_private_bytes(target, &bytes)
}

/// Ensure the base `/mnt/state` directory layout exists.
pub fn ensure_state_layout(state_dir: &Path) -> Result<(), BootError> {
    // Before creating `persist/current`, so an interrupted rollback is not mistaken for a new one.
    persist::recover_interrupted_restore(state_dir)?;
    for rel in [
        "persist/current",
        "cache/uxp/db",
        "cache/uxp/blobs",
        "home",
    ] {
        let dir = state_dir.join(rel);
        fs::create_dir_all(&dir).map_err(|e| BootError::io(&dir, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn atomic_write_private_bytes_creates_0600_file_and_0700_new_parent() {
        let tmp = TempDir::new().unwrap();
        let secret_dir = tmp.path().join("private-keys");
        let secret_file = secret_dir.join("publisher.seed");
        atomic_write_private_bytes(&secret_file, b"top-secret-seed\n").unwrap();

        assert_eq!(fs::read(&secret_file).unwrap(), b"top-secret-seed\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = fs::metadata(&secret_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
            let dir_mode = fs::metadata(&secret_dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
        }
    }
}
