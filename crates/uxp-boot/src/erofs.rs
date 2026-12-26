//! Deterministic `composefs` (EROFS v1 + OverlayFS `metacopy`/`redirect`) metadata image builder.
//!
//! Projects a directory tree (such as `/nix/store` closures) into a compact, read-only EROFS v1
//! image where:
//! - Small regular files (`<= max_inline_bytes`) are stored inline (`EROFS_INODE_FLAT_INLINE`).
//! - Larger regular files carry `trusted.overlay.redirect = "/<2-hex>/<blake3_cid>"` and
//!   `trusted.overlay.metacopy` extended attributes pointing into `@uxp-casd`'s verified CAS layer.
//! - Symbolic links become `S_IFLNK` inodes (inline when fitting within one 4 KiB block, or one
//!   dedicated data block for long link targets).
//! - Executable permission bits (`0o555` vs `0o444`) are preserved.
//!
//! Because every directory entry, symlink target, inline file payload, and external file BLAKE3
//! CID is deterministically encoded in the resulting EROFS image, `root_cid = BLAKE3(erofs_bytes)`
//! serves as a complete cryptographic Merkle root over the entire `/nix/store` generation.

use crate::initrd::CasStore;
use crate::{BootError, decode_hex_32, encode_hex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// EROFS v1 superblock magic (`0xe0f5e1e2`).
pub const EROFS_SUPER_MAGIC_V1: u32 = 0xe0f5_e1e2;
/// Byte offset of the EROFS superblock from the start of the image.
pub const EROFS_SUPER_OFFSET: usize = 1024;
/// Size of the EROFS superblock in bytes.
pub const EROFS_SUPER_SIZE: usize = 128;
/// EROFS block size (4096 bytes, `blkszbits = 12`).
pub const EROFS_BLOCK_SIZE: usize = 4096;
/// EROFS NID slot size in bytes.
pub const EROFS_SLOT_SIZE: usize = 32;
/// Extended EROFS inode (`erofs_inode_extended`) size in bytes.
pub const EROFS_INODE_EXTENDED_SIZE: usize = 64;

const EROFS_INODE_LAYOUT_PLAIN: u16 = 0;
const EROFS_INODE_LAYOUT_INLINE: u16 = 2;
const EROFS_NULL_ADDR: u32 = 0xffff_ffff;

const EROFS_FT_REG_FILE: u8 = 1;
const EROFS_FT_DIR: u8 = 2;
const EROFS_FT_SYMLINK: u8 = 7;

/// `EROFS_XATTR_INDEX_TRUSTED` (`"trusted."` prefix).
const EROFS_XATTR_INDEX_TRUSTED: u8 = 4;
const XATTR_OVERLAY_REDIRECT_SUFFIX: &[u8] = b"overlay.redirect";
const XATTR_OVERLAY_METACOPY_SUFFIX: &[u8] = b"overlay.metacopy";

const S_IFDIR: u16 = 0o040000;
const S_IFREG: u16 = 0o100000;
const S_IFLNK: u16 = 0o120000;

/// Options controlling deterministic EROFS metadata image generation.
#[derive(Clone, Debug)]
pub struct ErofsOptions {
    pub file_permissions: u16,
    pub executable_permissions: u16,
    pub dir_permissions: u16,
    pub mtime_sec: u64,
    /// Files up to this size are stored inline in the EROFS image instead of CAS redirect.
    pub max_inline_bytes: usize,
}

impl Default for ErofsOptions {
    fn default() -> Self {
        Self {
            file_permissions: 0o444,
            executable_permissions: 0o555,
            dir_permissions: 0o555,
            mtime_sec: 1,
            max_inline_bytes: 256,
        }
    }
}

/// Transport-independent entry for constructing an EROFS metadata image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErofsEntry {
    Directory {
        relative_path: String,
        mtime_sec: Option<u64>,
    },
    File {
        relative_path: String,
        size: u64,
        blob_cid: [u8; 32],
        inline_data: Option<Vec<u8>>,
        executable: bool,
        mtime_sec: Option<u64>,
    },
    Symlink {
        relative_path: String,
        target: String,
        mtime_sec: Option<u64>,
    },
}

/// Content-addressed blob reference recorded in a generation manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestBlob {
    pub cid: String,
    pub size: u64,
}

/// Summary of a built `/nix/store` EROFS image and its deduplicated CAS blobs.
#[derive(Clone, Debug)]
pub struct BuiltStoreImage {
    /// Deterministic EROFS v1 image bytes.
    pub erofs_bytes: Vec<u8>,
    /// `BLAKE3(erofs_bytes)` — pinned in `minos.cid` and `ReleaseStatement.root_cid`.
    pub root_cid: [u8; 32],
    /// Deduplicated external CAS blobs referenced by `trusted.overlay.redirect` xattrs.
    pub blobs: Vec<ManifestBlob>,
    /// Total number of filesystem inodes encoded in the EROFS image.
    pub total_inodes: u64,
    /// Total logical bytes across all files in the store closure.
    pub total_logical_bytes: u64,
}

#[derive(Debug)]
struct DirBuilderNode {
    subdirs: BTreeMap<String, DirBuilderNode>,
    files: BTreeMap<String, NodeSpec>,
    mtime_sec: Option<u64>,
}

impl DirBuilderNode {
    fn new() -> Self {
        Self {
            subdirs: BTreeMap::new(),
            files: BTreeMap::new(),
            mtime_sec: None,
        }
    }
}

#[derive(Clone, Debug)]
struct FileSpec {
    size: u64,
    redirect_path: Option<String>,
    inline_data: Option<Vec<u8>>,
    executable: bool,
    mtime_sec: Option<u64>,
}

#[derive(Clone, Debug)]
struct SymlinkSpec {
    target: String,
    mtime_sec: Option<u64>,
}

#[derive(Clone, Debug)]
enum NodeSpec {
    File(FileSpec),
    Symlink(SymlinkSpec),
}

#[derive(Clone, Debug)]
enum PlannedNodeKind {
    Directory {
        children: Vec<(String, usize, u8)>,
        nlink: u32,
        mtime_sec: Option<u64>,
    },
    File,
    SymlinkBlock(SymlinkSpec),
    SymlinkInline,
}

#[derive(Clone, Debug)]
struct PlannedNode {
    ino: u32,
    kind: PlannedNodeKind,
    encoded_inode_and_xattrs: Vec<u8>,
    inline_tail: Vec<u8>,
    nid: u64,
    inode_offset: usize,
}

fn align_up(value: usize, align: usize) -> usize {
    debug_assert!(align.is_power_of_two());
    (value + align - 1) & !(align - 1)
}

fn erofs_err(msg: impl Into<String>) -> BootError {
    BootError::ReleaseFormat(format!("EROFS builder: {}", msg.into()))
}

/// Validate that `bytes` starts with a structurally valid 4 KiB-aligned EROFS v1 superblock.
pub fn validate_erofs_superblock(bytes: &[u8]) -> Result<(), BootError> {
    if bytes.len() < EROFS_BLOCK_SIZE || !bytes.len().is_multiple_of(EROFS_BLOCK_SIZE) {
        return Err(erofs_err(format!(
            "invalid EROFS image size {} (must be a non-zero multiple of 4096)",
            bytes.len()
        )));
    }
    let sb = &bytes[EROFS_SUPER_OFFSET..EROFS_SUPER_OFFSET + EROFS_SUPER_SIZE];
    let magic = u32::from_le_bytes(sb[0..4].try_into().unwrap());
    if magic != EROFS_SUPER_MAGIC_V1 {
        return Err(erofs_err(format!(
            "invalid EROFS superblock magic {magic:#010x}"
        )));
    }
    let blkszbits = sb[12];
    if blkszbits != 12 {
        return Err(erofs_err(format!(
            "unsupported EROFS blkszbits {blkszbits} (expected 12)"
        )));
    }
    let blocks = u32::from_le_bytes(sb[36..40].try_into().unwrap()) as usize;
    let total_block_bytes = blocks
        .checked_mul(EROFS_BLOCK_SIZE)
        .ok_or_else(|| erofs_err("EROFS block count overflow"))?;
    if blocks == 0 || total_block_bytes > bytes.len() {
        return Err(erofs_err(format!(
            "invalid EROFS superblock blocks={blocks} for image size {}",
            bytes.len()
        )));
    }
    let meta_blkaddr = u32::from_le_bytes(sb[40..44].try_into().unwrap()) as usize;
    let meta_offset = meta_blkaddr
        .checked_mul(EROFS_BLOCK_SIZE)
        .ok_or_else(|| erofs_err("EROFS meta_blkaddr overflow"))?;
    if meta_offset >= bytes.len() {
        return Err(erofs_err(format!(
            "EROFS meta_blkaddr {meta_blkaddr} out of bounds for image size {}",
            bytes.len()
        )));
    }
    let root_nid = u16::from_le_bytes(sb[14..16].try_into().unwrap()) as usize;
    let root_end = root_nid
        .checked_mul(EROFS_SLOT_SIZE)
        .and_then(|o| meta_offset.checked_add(o))
        .and_then(|o| o.checked_add(EROFS_SLOT_SIZE))
        .ok_or_else(|| erofs_err("EROFS root_nid offset overflow"))?;
    if root_end > bytes.len() {
        return Err(erofs_err(format!(
            "EROFS root_nid {root_nid} out of bounds for image size {}",
            bytes.len()
        )));
    }
    Ok(())
}

/// Walk all directories, inodes, and `trusted.overlay.redirect` xattrs inside a verified EROFS v1
/// image, returning the canonical lowercase 64-hex set of every referenced external CAS blob CID.
pub fn extract_cas_redirect_cids(erofs_bytes: &[u8]) -> Result<BTreeSet<String>, BootError> {
    validate_erofs_superblock(erofs_bytes)?;
    let sb = &erofs_bytes[EROFS_SUPER_OFFSET..EROFS_SUPER_OFFSET + EROFS_SUPER_SIZE];
    let root_nid = u16::from_le_bytes(sb[14..16].try_into().unwrap()) as u64;
    let meta_blkaddr = u32::from_le_bytes(sb[40..44].try_into().unwrap()) as usize;
    let xattr_blkaddr = u32::from_le_bytes(sb[44..48].try_into().unwrap()) as usize;
    let meta_base = meta_blkaddr * EROFS_BLOCK_SIZE;

    let mut cids = BTreeSet::new();
    let mut visited_nids = BTreeSet::new();
    let mut stack = vec![root_nid];

    while let Some(nid) = stack.pop() {
        if !visited_nids.insert(nid) {
            continue;
        }
        let nid_usize = usize::try_from(nid).map_err(|_| erofs_err("EROFS nid overflow"))?;
        let off = nid_usize
            .checked_mul(EROFS_SLOT_SIZE)
            .and_then(|o| meta_base.checked_add(o))
            .ok_or_else(|| erofs_err("EROFS inode offset overflow"))?;
        let min_end = off
            .checked_add(32)
            .ok_or_else(|| erofs_err("EROFS inode bounds overflow"))?;
        if min_end > erofs_bytes.len() {
            return Err(erofs_err(format!("EROFS inode nid={nid} out of bounds")));
        }

        let i_format = u16::from_le_bytes(erofs_bytes[off..off + 2].try_into().unwrap());
        let is_extended = (i_format & 1) != 0;
        let layout = (i_format >> 1) & 0x7;
        let hdr_size = if is_extended {
            EROFS_INODE_EXTENDED_SIZE
        } else {
            32
        };
        let hdr_end = off
            .checked_add(hdr_size)
            .ok_or_else(|| erofs_err("EROFS inode header overflow"))?;
        if hdr_end > erofs_bytes.len() {
            return Err(erofs_err(format!(
                "EROFS extended inode nid={nid} truncated"
            )));
        }

        let xattr_icount = u16::from_le_bytes(erofs_bytes[off + 2..off + 4].try_into().unwrap());
        let i_mode = u16::from_le_bytes(erofs_bytes[off + 4..off + 6].try_into().unwrap());
        let i_size: u64 = if is_extended {
            u64::from_le_bytes(erofs_bytes[off + 8..off + 16].try_into().unwrap())
        } else {
            u32::from_le_bytes(erofs_bytes[off + 8..off + 12].try_into().unwrap()) as u64
        };
        let u_blkaddr = u32::from_le_bytes(erofs_bytes[off + 16..off + 20].try_into().unwrap());

        let xattr_ibody_len = if xattr_icount == 0 {
            0usize
        } else {
            12 + (xattr_icount as usize - 1) * 4
        };
        let xattr_end = hdr_end
            .checked_add(xattr_ibody_len)
            .ok_or_else(|| erofs_err("EROFS xattr ibody overflow"))?;
        if xattr_end > erofs_bytes.len() {
            return Err(erofs_err(format!(
                "EROFS xattr ibody for nid={nid} out of bounds"
            )));
        }

        if xattr_ibody_len > 0 {
            let ibody = &erofs_bytes[hdr_end..xattr_end];
            let shared_count = ibody[4] as usize;
            let shared_bytes = shared_count * 4;
            if 12 + shared_bytes > ibody.len() {
                return Err(erofs_err("EROFS shared xattr header out of bounds"));
            }
            for s in 0..shared_count {
                let idx = u32::from_le_bytes(
                    ibody[12 + s * 4..12 + (s + 1) * 4].try_into().unwrap(),
                ) as usize;
                let shared_off = xattr_blkaddr
                    .checked_mul(EROFS_BLOCK_SIZE)
                    .and_then(|b| idx.checked_mul(4).and_then(|x| b.checked_add(x)))
                    .ok_or_else(|| erofs_err("EROFS shared xattr offset overflow"))?;
                if shared_off >= erofs_bytes.len() {
                    return Err(erofs_err("EROFS shared xattr offset out of bounds"));
                }
                let _ = parse_erofs_xattr_entry(&erofs_bytes[shared_off..], &mut cids)?;
            }

            let mut pos = 12 + shared_bytes;
            while pos < ibody.len() {
                let consumed = parse_erofs_xattr_entry(&ibody[pos..], &mut cids)?;
                pos += consumed;
            }
        }

        if (i_mode & 0o170000) == S_IFDIR {
            let dir_size = usize::try_from(i_size)
                .map_err(|_| erofs_err("EROFS directory size overflow"))?;
            match layout {
                EROFS_INODE_LAYOUT_PLAIN => {
                    let num_blocks = dir_size.div_ceil(EROFS_BLOCK_SIZE);
                    for blk_idx in 0..num_blocks {
                        let blk = (u_blkaddr as usize)
                            .checked_add(blk_idx)
                            .ok_or_else(|| erofs_err("EROFS directory block overflow"))?;
                        let blk_off = blk
                            .checked_mul(EROFS_BLOCK_SIZE)
                            .ok_or_else(|| erofs_err("EROFS directory offset overflow"))?;
                        let rem = dir_size - blk_idx * EROFS_BLOCK_SIZE;
                        let blk_len = rem.min(EROFS_BLOCK_SIZE);
                        let blk_end = blk_off
                            .checked_add(blk_len)
                            .ok_or_else(|| erofs_err("EROFS directory block bounds overflow"))?;
                        if blk_end > erofs_bytes.len() {
                            return Err(erofs_err("EROFS directory block out of bounds"));
                        }
                        parse_erofs_dir_block(&erofs_bytes[blk_off..blk_end], &mut stack)?;
                    }
                }
                EROFS_INODE_LAYOUT_INLINE => {
                    let full_blocks = dir_size / EROFS_BLOCK_SIZE;
                    let tail_len = dir_size % EROFS_BLOCK_SIZE;
                    for blk_idx in 0..full_blocks {
                        let blk = (u_blkaddr as usize)
                            .checked_add(blk_idx)
                            .ok_or_else(|| erofs_err("EROFS inline directory block overflow"))?;
                        let blk_off = blk
                            .checked_mul(EROFS_BLOCK_SIZE)
                            .ok_or_else(|| erofs_err("EROFS inline directory offset overflow"))?;
                        let blk_end = blk_off
                            .checked_add(EROFS_BLOCK_SIZE)
                            .ok_or_else(|| erofs_err("EROFS inline directory end overflow"))?;
                        if blk_end > erofs_bytes.len() {
                            return Err(erofs_err("EROFS inline directory block out of bounds"));
                        }
                        parse_erofs_dir_block(&erofs_bytes[blk_off..blk_end], &mut stack)?;
                    }
                    if tail_len > 0 {
                        let tail_end = xattr_end
                            .checked_add(tail_len)
                            .ok_or_else(|| erofs_err("EROFS inline directory tail overflow"))?;
                        if tail_end > erofs_bytes.len() {
                            return Err(erofs_err("EROFS inline directory tail out of bounds"));
                        }
                        parse_erofs_dir_block(&erofs_bytes[xattr_end..tail_end], &mut stack)?;
                    }
                }
                other => {
                    return Err(erofs_err(format!(
                        "unsupported EROFS directory layout {other} for nid={nid}"
                    )));
                }
            }
        }
    }

    Ok(cids)
}

fn parse_erofs_xattr_entry(slice: &[u8], cids: &mut BTreeSet<String>) -> Result<usize, BootError> {
    if slice.len() < 4 {
        return Err(erofs_err("truncated EROFS xattr entry header"));
    }
    let name_len = slice[0] as usize;
    let name_index = slice[1];
    let value_len = u16::from_le_bytes([slice[2], slice[3]]) as usize;
    let raw_len = 4usize
        .checked_add(name_len)
        .and_then(|n| n.checked_add(value_len))
        .ok_or_else(|| erofs_err("EROFS xattr entry length overflow"))?;
    let padded_len = align_up(raw_len, 4);
    if padded_len > slice.len() {
        return Err(erofs_err("truncated EROFS xattr entry payload"));
    }
    let name_suffix = &slice[4..4 + name_len];
    let value = &slice[4 + name_len..4 + name_len + value_len];
    if name_index == EROFS_XATTR_INDEX_TRUSTED && name_suffix == XATTR_OVERLAY_REDIRECT_SUFFIX {
        cids.insert(parse_redirect_cid(value)?);
    }
    Ok(padded_len)
}

fn parse_redirect_cid(value: &[u8]) -> Result<String, BootError> {
    let s = std::str::from_utf8(value)
        .map_err(|_| erofs_err("non-UTF-8 trusted.overlay.redirect xattr"))?;
    let rel = s.strip_prefix('/').ok_or_else(|| {
        erofs_err(format!(
            "trusted.overlay.redirect must start with '/': {s:?}"
        ))
    })?;
    let (shard, cid_str) = rel.split_once('/').ok_or_else(|| {
        erofs_err(format!(
            "trusted.overlay.redirect must be '/<2-hex>/<64-hex>': {s:?}"
        ))
    })?;
    if shard.len() != 2 || cid_str.len() != 64 {
        return Err(erofs_err(format!(
            "invalid CAS redirect path length in {s:?}"
        )));
    }
    decode_hex_32(cid_str)?;
    let cid_lower = cid_str.to_ascii_lowercase();
    if shard.to_ascii_lowercase() != cid_lower[..2] {
        return Err(erofs_err(format!(
            "CAS redirect shard mismatch in {s:?}"
        )));
    }
    Ok(cid_lower)
}

fn parse_erofs_dir_block(block: &[u8], stack: &mut Vec<u64>) -> Result<(), BootError> {
    if block.len() < 12 {
        return Err(erofs_err("truncated EROFS directory block"));
    }
    let nameoff_0 = u16::from_le_bytes(block[8..10].try_into().unwrap()) as usize;
    if nameoff_0 < 12 || !nameoff_0.is_multiple_of(12) || nameoff_0 > block.len() {
        return Err(erofs_err(format!(
            "invalid EROFS dirent nameoff[0]={nameoff_0}"
        )));
    }
    let count = nameoff_0 / 12;
    for k in 0..count {
        let entry_off = k * 12;
        let child_nid = u64::from_le_bytes(block[entry_off..entry_off + 8].try_into().unwrap());
        let start = u16::from_le_bytes(block[entry_off + 8..entry_off + 10].try_into().unwrap())
            as usize;
        let raw_end = if k + 1 < count {
            u16::from_le_bytes(
                block[(k + 1) * 12 + 8..(k + 1) * 12 + 10]
                    .try_into()
                    .unwrap(),
            ) as usize
        } else {
            block.len()
        };
        if start < nameoff_0 || start > raw_end || raw_end > block.len() {
            return Err(erofs_err("invalid EROFS dirent name bounds"));
        }
        let raw_name = &block[start..raw_end];
        let name = match raw_name.iter().position(|&b| b == 0) {
            Some(nul) => &raw_name[..nul],
            None => raw_name,
        };
        if name.is_empty() {
            return Err(erofs_err("empty EROFS dirent name"));
        }
        if name != b"." && name != b".." {
            stack.push(child_nid);
        }
    }
    Ok(())
}

/// Walk a list of store paths inside `store_root` (e.g. `/nix/store`), populate `cas` with all
/// non-inline file blobs, and return the deterministic `composefs` EROFS image + `root_cid`.
pub fn build_erofs_from_store_paths(
    store_root: &Path,
    store_paths: &[PathBuf],
    cas: &CasStore,
    options: &ErofsOptions,
) -> Result<BuiltStoreImage, BootError> {
    cas.ensure_shard_dirs()?;
    let mut entries = Vec::new();
    let mut seen_blobs: BTreeMap<String, u64> = BTreeMap::new();
    let mut visited_rel: BTreeSet<String> = BTreeSet::new();
    let mut total_logical_bytes = 0u64;

    let mut sorted_paths = store_paths.to_vec();
    sorted_paths.sort();
    sorted_paths.dedup();

    for raw_path in &sorted_paths {
        // Accept either `/nix/store/<drv>` (stripping `/nix/store` to locate inside `store_root`)
        // or a direct path already rooted under `store_root`.
        let (host_path, rel_root) = resolve_store_entry_path(store_root, raw_path)?;
        if !visited_rel.insert(rel_root.clone()) {
            continue;
        }
        ingest_host_tree(
            &host_path,
            &rel_root,
            cas,
            options,
            &mut entries,
            &mut seen_blobs,
            &mut total_logical_bytes,
        )?;
    }

    let (erofs_bytes, total_inodes) = build_composefs_erofs(&entries, options)?;
    let root_cid = *blake3::hash(&erofs_bytes).as_bytes();
    let blobs = seen_blobs
        .into_iter()
        .map(|(cid, size)| ManifestBlob { cid, size })
        .collect();

    Ok(BuiltStoreImage {
        erofs_bytes,
        root_cid,
        blobs,
        total_inodes,
        total_logical_bytes,
    })
}

fn resolve_store_entry_path(
    store_root: &Path,
    raw_path: &Path,
) -> Result<(PathBuf, String), BootError> {
    if let Ok(stripped) = raw_path.strip_prefix(store_root) {
        let rel = normalize_rel_path(stripped)?;
        return Ok((raw_path.to_path_buf(), rel));
    }
    if let Ok(stripped) = raw_path.strip_prefix("/nix/store") {
        let rel = normalize_rel_path(stripped)?;
        return Ok((store_root.join(&rel), rel));
    }
    let name = raw_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| erofs_err(format!("invalid store path {}", raw_path.display())))?;
    Ok((store_root.join(name), name.to_string()))
}

fn normalize_rel_path(path: &Path) -> Result<String, BootError> {
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(os) => {
                let s = os
                    .to_str()
                    .ok_or_else(|| erofs_err("store path must be valid UTF-8"))?;
                if s.is_empty() {
                    continue;
                }
                parts.push(s);
            }
            Component::CurDir => {}
            _ => {
                return Err(erofs_err(format!(
                    "disallowed path component in {}",
                    path.display()
                )));
            }
        }
    }
    if parts.is_empty() {
        return Err(erofs_err("empty relative store path"));
    }
    Ok(parts.join("/"))
}

fn ingest_host_tree(
    host_path: &Path,
    rel_path: &str,
    cas: &CasStore,
    options: &ErofsOptions,
    entries: &mut Vec<ErofsEntry>,
    seen_blobs: &mut BTreeMap<String, u64>,
    total_logical_bytes: &mut u64,
) -> Result<(), BootError> {
    let meta = fs::symlink_metadata(host_path).map_err(|e| BootError::io(host_path, e))?;
    let ft = meta.file_type();

    if ft.is_symlink() {
        let target = fs::read_link(host_path).map_err(|e| BootError::io(host_path, e))?;
        let target_str = target
            .to_str()
            .ok_or_else(|| erofs_err(format!("non-UTF-8 symlink at {}", host_path.display())))?
            .to_string();
        entries.push(ErofsEntry::Symlink {
            relative_path: rel_path.to_string(),
            target: target_str,
            mtime_sec: Some(options.mtime_sec),
        });
    } else if ft.is_dir() {
        entries.push(ErofsEntry::Directory {
            relative_path: rel_path.to_string(),
            mtime_sec: Some(options.mtime_sec),
        });
        let mut children: Vec<_> = fs::read_dir(host_path)
            .map_err(|e| BootError::io(host_path, e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| BootError::io(host_path, e))?;
        children.sort_by_key(|e| e.file_name());
        for child in children {
            let name = child
                .file_name()
                .into_string()
                .map_err(|_| erofs_err("non-UTF-8 directory entry"))?;
            let child_rel = format!("{rel_path}/{name}");
            ingest_host_tree(
                &child.path(),
                &child_rel,
                cas,
                options,
                entries,
                seen_blobs,
                total_logical_bytes,
            )?;
        }
    } else if ft.is_file() {
        let data = fs::read(host_path).map_err(|e| BootError::io(host_path, e))?;
        let size = data.len() as u64;
        *total_logical_bytes = total_logical_bytes.saturating_add(size);

        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            (meta.permissions().mode() & 0o111) != 0
        };
        #[cfg(not(unix))]
        let executable = false;

        let blob_cid = *blake3::hash(&data).as_bytes();
        let inline_data = if data.len() <= options.max_inline_bytes {
            Some(data)
        } else {
            let cid_hex = encode_hex(&blob_cid);
            let dst = cas.blob_path(&cid_hex);
            let existing_valid = seen_blobs.contains_key(&cid_hex)
                || (dst.exists() && cas.read_verified_blob(&blob_cid).is_ok());
            if !existing_valid {
                cas.write_verified_blob(&data)?;
            }
            seen_blobs.insert(cid_hex, size);
            None
        };

        entries.push(ErofsEntry::File {
            relative_path: rel_path.to_string(),
            size,
            blob_cid,
            inline_data,
            executable,
            mtime_sec: Some(options.mtime_sec),
        });
    }

    Ok(())
}

/// Build a deterministic `composefs` EROFS v1 metadata image from [`ErofsEntry`] items.
/// Returns `(erofs_image_bytes, total_inode_count)`.
pub fn build_composefs_erofs(
    entries: &[ErofsEntry],
    options: &ErofsOptions,
) -> Result<(Vec<u8>, u64), BootError> {
    let mut root_tree = DirBuilderNode::new();

    for entry in entries {
        match entry {
            ErofsEntry::Directory {
                relative_path,
                mtime_sec,
            } => {
                insert_dir_into_tree(&mut root_tree, Path::new(relative_path), *mtime_sec)?;
            }
            ErofsEntry::File {
                relative_path,
                size,
                blob_cid,
                inline_data,
                executable,
                mtime_sec,
            } => {
                let spec = if let Some(inline) = inline_data
                    && inline.len() <= options.max_inline_bytes
                {
                    if inline.len() as u64 != *size {
                        return Err(erofs_err(format!(
                            "inline data size mismatch for {relative_path}"
                        )));
                    }
                    FileSpec {
                        size: *size,
                        redirect_path: None,
                        inline_data: Some(inline.clone()),
                        executable: *executable,
                        mtime_sec: *mtime_sec,
                    }
                } else {
                    let cid_hex = encode_hex(blob_cid);
                    let redirect_path = format!("/{}/{cid_hex}", &cid_hex[..2]);
                    FileSpec {
                        size: *size,
                        redirect_path: Some(redirect_path),
                        inline_data: None,
                        executable: *executable,
                        mtime_sec: *mtime_sec,
                    }
                };
                insert_file_into_tree(
                    &mut root_tree,
                    Path::new(relative_path),
                    NodeSpec::File(spec),
                )?;
            }
            ErofsEntry::Symlink {
                relative_path,
                target,
                mtime_sec,
            } => {
                if target.is_empty() || target.len() > 4095 || target.contains('\0') {
                    return Err(erofs_err(
                        "symlink target must be 1..=4095 non-NUL UTF-8 bytes",
                    ));
                }
                insert_file_into_tree(
                    &mut root_tree,
                    Path::new(relative_path),
                    NodeSpec::Symlink(SymlinkSpec {
                        target: target.clone(),
                        mtime_sec: *mtime_sec,
                    }),
                )?;
            }
        }
    }

    encode_erofs_tree(&root_tree, options)
}

fn split_components(relative_path: &Path) -> Result<Vec<String>, BootError> {
    let norm = normalize_rel_path(relative_path)?;
    Ok(norm.split('/').map(str::to_owned).collect())
}

fn insert_dir_into_tree(
    root: &mut DirBuilderNode,
    relative_path: &Path,
    mtime_sec: Option<u64>,
) -> Result<(), BootError> {
    let components = split_components(relative_path)?;
    let mut current = root;
    for dir_name in &components {
        if current.files.contains_key(dir_name) {
            return Err(erofs_err(format!("path conflict at '{dir_name}'")));
        }
        current = current
            .subdirs
            .entry(dir_name.clone())
            .or_insert_with(DirBuilderNode::new);
    }
    if mtime_sec.is_some() {
        current.mtime_sec = mtime_sec;
    }
    Ok(())
}

fn insert_file_into_tree(
    root: &mut DirBuilderNode,
    relative_path: &Path,
    spec: NodeSpec,
) -> Result<(), BootError> {
    let components = split_components(relative_path)?;
    let mut current = root;
    for dir_name in &components[..components.len() - 1] {
        if current.files.contains_key(dir_name) {
            return Err(erofs_err(format!("path conflict at '{dir_name}'")));
        }
        current = current
            .subdirs
            .entry(dir_name.clone())
            .or_insert_with(DirBuilderNode::new);
    }
    let file_name = components.last().unwrap().clone();
    if current.subdirs.contains_key(&file_name) || current.files.contains_key(&file_name) {
        return Err(erofs_err(format!("duplicate entry '{file_name}'")));
    }
    current.files.insert(file_name, spec);
    Ok(())
}

fn encode_trusted_xattr_entry(name_suffix: &[u8], value: &[u8]) -> Result<Vec<u8>, BootError> {
    let name_len = u8::try_from(name_suffix.len()).map_err(|_| erofs_err("xattr name too long"))?;
    let value_len = u16::try_from(value.len()).map_err(|_| erofs_err("xattr value too long"))?;
    let raw_len = 4 + name_suffix.len() + value.len();
    let padded_len = align_up(raw_len, 4);
    let mut buf = Vec::with_capacity(padded_len);
    buf.push(name_len);
    buf.push(EROFS_XATTR_INDEX_TRUSTED);
    buf.extend_from_slice(&value_len.to_le_bytes());
    buf.extend_from_slice(name_suffix);
    buf.extend_from_slice(value);
    buf.resize(padded_len, 0);
    Ok(buf)
}

fn encode_redirect_xattr_body(redirect_path: &str) -> Result<(u16, Vec<u8>), BootError> {
    let mut body = vec![0u8; 12]; // erofs_xattr_ibody_header
    let redirect_entry =
        encode_trusted_xattr_entry(XATTR_OVERLAY_REDIRECT_SUFFIX, redirect_path.as_bytes())?;
    let metacopy_entry = encode_trusted_xattr_entry(XATTR_OVERLAY_METACOPY_SUFFIX, b"")?;
    body.extend_from_slice(&redirect_entry);
    body.extend_from_slice(&metacopy_entry);
    let icount =
        u16::try_from(1 + (body.len() - 12) / 4).map_err(|_| erofs_err("xattr icount overflow"))?;
    Ok((icount, body))
}

#[allow(clippy::too_many_arguments)]
fn encode_extended_inode(
    layout: u16,
    xattr_icount: u16,
    mode: u16,
    nlink: u32,
    size: u64,
    u_blkaddr: u32,
    ino: u32,
    mtime_sec: u64,
) -> [u8; EROFS_INODE_EXTENDED_SIZE] {
    let mut buf = [0u8; EROFS_INODE_EXTENDED_SIZE];
    let i_format = 1u16 | ((layout & 0x7) << 1);
    buf[0..2].copy_from_slice(&i_format.to_le_bytes());
    buf[2..4].copy_from_slice(&xattr_icount.to_le_bytes());
    buf[4..6].copy_from_slice(&mode.to_le_bytes());
    buf[6..8].copy_from_slice(&0u16.to_le_bytes());
    buf[8..16].copy_from_slice(&size.to_le_bytes());
    buf[16..20].copy_from_slice(&u_blkaddr.to_le_bytes());
    buf[20..24].copy_from_slice(&ino.to_le_bytes());
    buf[24..28].copy_from_slice(&0u32.to_le_bytes()); // uid = 0
    buf[28..32].copy_from_slice(&0u32.to_le_bytes()); // gid = 0
    buf[32..40].copy_from_slice(&mtime_sec.to_le_bytes());
    buf[40..44].copy_from_slice(&0u32.to_le_bytes()); // mtime_nsec = 0
    buf[44..48].copy_from_slice(&nlink.to_le_bytes());
    buf
}

fn encode_directory_blocks(
    self_nid: u64,
    parent_nid: u64,
    children: &[(String, u64, u8)],
) -> Result<Vec<u8>, BootError> {
    let mut all_entries: Vec<(&[u8], u64, u8)> = Vec::with_capacity(2 + children.len());
    all_entries.push((b".", self_nid, EROFS_FT_DIR));
    all_entries.push((b"..", parent_nid, EROFS_FT_DIR));
    for (name, nid, ft) in children {
        all_entries.push((name.as_bytes(), *nid, *ft));
    }
    // Linux EROFS performs binary search (`memcmp`) across ALL dirents in each block,
    // including "." (0x2e) and ".." (0x2e, 0x2e), so names starting with '!'..'-' (< 0x2e)
    // or ".-" (< "..") MUST be sorted together with "." and "..".
    all_entries.sort_by(|a, b| a.0.cmp(b.0));

    let mut blocks = Vec::new();
    let mut idx = 0usize;
    while idx < all_entries.len() {
        let start_idx = idx;
        let mut header_bytes = 0usize;
        let mut names_bytes = 0usize;
        while idx < all_entries.len() {
            let name_len = all_entries[idx].0.len();
            if name_len == 0 || name_len > 255 {
                return Err(erofs_err("directory entry name must be 1..=255 bytes"));
            }
            if header_bytes + 12 + names_bytes + name_len > EROFS_BLOCK_SIZE {
                break;
            }
            header_bytes += 12;
            names_bytes += name_len;
            idx += 1;
        }
        if idx == start_idx {
            return Err(erofs_err("directory entry exceeds 4 KiB EROFS block"));
        }

        let mut block = vec![0u8; EROFS_BLOCK_SIZE];
        let mut name_offset = header_bytes;
        for (slot, (name, nid, file_type)) in all_entries[start_idx..idx].iter().enumerate() {
            let dirent_off = slot * 12;
            let nameoff_u16 =
                u16::try_from(name_offset).map_err(|_| erofs_err("dirent name offset overflow"))?;
            block[dirent_off..dirent_off + 8].copy_from_slice(&nid.to_le_bytes());
            block[dirent_off + 8..dirent_off + 10].copy_from_slice(&nameoff_u16.to_le_bytes());
            block[dirent_off + 10] = *file_type;
            block[dirent_off + 11] = 0;
            block[name_offset..name_offset + name.len()].copy_from_slice(name);
            name_offset += name.len();
        }
        blocks.extend_from_slice(&block);
    }

    Ok(blocks)
}

fn flatten_tree(
    node: &DirBuilderNode,
    options: &ErofsOptions,
    nodes: &mut Vec<PlannedNode>,
) -> Result<usize, BootError> {
    let dir_index = nodes.len();
    let ino = u32::try_from(dir_index + 1).map_err(|_| erofs_err("inode count overflow"))?;
    let nlink = u32::try_from(2 + node.subdirs.len()).map_err(|_| erofs_err("nlink overflow"))?;
    nodes.push(PlannedNode {
        ino,
        kind: PlannedNodeKind::Directory {
            children: Vec::new(),
            nlink,
            mtime_sec: node.mtime_sec,
        },
        encoded_inode_and_xattrs: vec![0u8; EROFS_INODE_EXTENDED_SIZE],
        inline_tail: Vec::new(),
        nid: 0,
        inode_offset: 0,
    });

    let mut children = Vec::with_capacity(node.subdirs.len() + node.files.len());
    for (name, subdir) in &node.subdirs {
        let child_idx = flatten_tree(subdir, options, nodes)?;
        children.push((name.clone(), child_idx, EROFS_FT_DIR));
    }
    for (name, spec) in &node.files {
        let spec = match spec {
            NodeSpec::File(spec) => spec,
            NodeSpec::Symlink(link) => {
                let link_idx = plan_symlink(link, options, nodes)?;
                children.push((name.clone(), link_idx, EROFS_FT_SYMLINK));
                continue;
            }
        };

        let file_idx = nodes.len();
        let file_ino =
            u32::try_from(file_idx + 1).map_err(|_| erofs_err("inode count overflow"))?;
        let (xattr_icount, xattr_body, inline_tail) = if let Some(inline_bytes) = &spec.inline_data
        {
            (0u16, Vec::new(), inline_bytes.clone())
        } else {
            let redirect = spec
                .redirect_path
                .as_deref()
                .ok_or_else(|| erofs_err("missing redirect path for non-inline file"))?;
            let (icount, body) = encode_redirect_xattr_body(redirect)?;
            (icount, body, Vec::new())
        };

        let mut encoded = Vec::with_capacity(EROFS_INODE_EXTENDED_SIZE + xattr_body.len());
        encoded.resize(EROFS_INODE_EXTENDED_SIZE, 0);
        encoded.extend_from_slice(&xattr_body);

        let layout = if spec.inline_data.is_some() {
            EROFS_INODE_LAYOUT_INLINE
        } else {
            EROFS_INODE_LAYOUT_PLAIN
        };
        let perms = if spec.executable {
            options.executable_permissions
        } else {
            options.file_permissions
        };
        let inode_bytes = encode_extended_inode(
            layout,
            xattr_icount,
            S_IFREG | (perms & 0o7777),
            1,
            spec.size,
            EROFS_NULL_ADDR,
            file_ino,
            spec.mtime_sec.unwrap_or(options.mtime_sec),
        );
        encoded[..EROFS_INODE_EXTENDED_SIZE].copy_from_slice(&inode_bytes);

        nodes.push(PlannedNode {
            ino: file_ino,
            kind: PlannedNodeKind::File,
            encoded_inode_and_xattrs: encoded,
            inline_tail,
            nid: 0,
            inode_offset: 0,
        });
        children.push((name.clone(), file_idx, EROFS_FT_REG_FILE));
    }

    if let PlannedNodeKind::Directory { children: slot, .. } = &mut nodes[dir_index].kind {
        *slot = children;
    }
    Ok(dir_index)
}

fn plan_symlink(
    link: &SymlinkSpec,
    options: &ErofsOptions,
    nodes: &mut Vec<PlannedNode>,
) -> Result<usize, BootError> {
    let link_idx = nodes.len();
    let ino = u32::try_from(link_idx + 1).map_err(|_| erofs_err("inode count overflow"))?;
    let target = link.target.as_bytes();
    let inline = EROFS_INODE_EXTENDED_SIZE + target.len() <= EROFS_BLOCK_SIZE;
    let (layout, inline_tail, kind) = if inline {
        (
            EROFS_INODE_LAYOUT_INLINE,
            target.to_vec(),
            PlannedNodeKind::SymlinkInline,
        )
    } else {
        (
            EROFS_INODE_LAYOUT_PLAIN,
            Vec::new(),
            PlannedNodeKind::SymlinkBlock(link.clone()),
        )
    };
    let inode_bytes = encode_extended_inode(
        layout,
        0,
        S_IFLNK | 0o777,
        1,
        target.len() as u64,
        EROFS_NULL_ADDR,
        ino,
        link.mtime_sec.unwrap_or(options.mtime_sec),
    );
    nodes.push(PlannedNode {
        ino,
        kind,
        encoded_inode_and_xattrs: inode_bytes.to_vec(),
        inline_tail,
        nid: 0,
        inode_offset: 0,
    });
    Ok(link_idx)
}

fn encode_erofs_tree(
    root_tree: &DirBuilderNode,
    options: &ErofsOptions,
) -> Result<(Vec<u8>, u64), BootError> {
    let mut nodes = Vec::new();
    let root_idx = flatten_tree(root_tree, options, &mut nodes)?;
    debug_assert_eq!(root_idx, 0);

    // Reserve bytes 0..2048 for boot sector + superblock; root inode begins at offset 2048 (nid = 64).
    let mut cursor = 2048usize;
    for node in &mut nodes {
        let total_node_bytes = node.encoded_inode_and_xattrs.len() + node.inline_tail.len();
        if !node.inline_tail.is_empty() {
            let block_rem = EROFS_BLOCK_SIZE - (cursor % EROFS_BLOCK_SIZE);
            if total_node_bytes > block_rem {
                cursor = align_up(cursor, EROFS_BLOCK_SIZE);
            }
        }
        node.inode_offset = cursor;
        node.nid = u64::try_from(cursor / EROFS_SLOT_SIZE).map_err(|_| erofs_err("nid overflow"))?;
        cursor = align_up(cursor + total_node_bytes, EROFS_SLOT_SIZE);
    }

    let metadata_end = align_up(cursor, EROFS_BLOCK_SIZE);
    let mut current_data_block =
        u32::try_from(metadata_end / EROFS_BLOCK_SIZE).map_err(|_| erofs_err("block overflow"))?;
    let mut dir_data_payloads: Vec<(usize, Vec<u8>)> = Vec::new();

    let mut parent_nids = vec![nodes[0].nid; nodes.len()];
    for idx in 0..nodes.len() {
        let self_nid = nodes[idx].nid;
        if let PlannedNodeKind::Directory { children, .. } = &nodes[idx].kind {
            for &(_, child_idx, ft) in children {
                if ft == EROFS_FT_DIR {
                    parent_nids[child_idx] = self_nid;
                }
            }
        }
    }

    for idx in 0..nodes.len() {
        let self_nid = nodes[idx].nid;
        let parent_nid = parent_nids[idx];
        let dir_info = match &nodes[idx].kind {
            PlannedNodeKind::Directory {
                children,
                nlink,
                mtime_sec,
            } => {
                let resolved: Vec<(String, u64, u8)> = children
                    .iter()
                    .map(|(name, child_idx, ft)| (name.clone(), nodes[*child_idx].nid, *ft))
                    .collect();
                Some((resolved, *nlink, *mtime_sec))
            }
            PlannedNodeKind::SymlinkBlock(link) => {
                let mut block = link.target.as_bytes().to_vec();
                block.resize(EROFS_BLOCK_SIZE, 0);
                let start_block = current_data_block;
                current_data_block = current_data_block
                    .checked_add(1)
                    .ok_or_else(|| erofs_err("block count overflow"))?;
                nodes[idx].encoded_inode_and_xattrs[16..20]
                    .copy_from_slice(&start_block.to_le_bytes());
                dir_data_payloads.push((start_block as usize * EROFS_BLOCK_SIZE, block));
                None
            }
            PlannedNodeKind::File | PlannedNodeKind::SymlinkInline => None,
        };

        if let Some((resolved_children, nlink, dir_mtime)) = dir_info {
            let dir_blocks = encode_directory_blocks(self_nid, parent_nid, &resolved_children)?;
            let block_count = u32::try_from(dir_blocks.len() / EROFS_BLOCK_SIZE)
                .map_err(|_| erofs_err("dir block count overflow"))?;
            let dir_size = dir_blocks.len() as u64;
            let start_block = current_data_block;
            current_data_block = current_data_block
                .checked_add(block_count)
                .ok_or_else(|| erofs_err("block count overflow"))?;
            let inode_bytes = encode_extended_inode(
                EROFS_INODE_LAYOUT_PLAIN,
                0,
                S_IFDIR | (options.dir_permissions & 0o7777),
                nlink,
                dir_size,
                start_block,
                nodes[idx].ino,
                dir_mtime.unwrap_or(options.mtime_sec),
            );
            nodes[idx].encoded_inode_and_xattrs[..EROFS_INODE_EXTENDED_SIZE]
                .copy_from_slice(&inode_bytes);
            dir_data_payloads.push((start_block as usize * EROFS_BLOCK_SIZE, dir_blocks));
        }
    }

    let total_blocks = current_data_block;
    let total_bytes = total_blocks as usize * EROFS_BLOCK_SIZE;
    let mut image = vec![0u8; total_bytes];

    for node in &nodes {
        let start = node.inode_offset;
        let end_meta = start + node.encoded_inode_and_xattrs.len();
        image[start..end_meta].copy_from_slice(&node.encoded_inode_and_xattrs);
        if !node.inline_tail.is_empty() {
            image[end_meta..end_meta + node.inline_tail.len()].copy_from_slice(&node.inline_tail);
        }
    }

    for (offset, dir_bytes) in dir_data_payloads {
        image[offset..offset + dir_bytes.len()].copy_from_slice(&dir_bytes);
    }

    let root_nid = u16::try_from(nodes[0].nid).map_err(|_| erofs_err("root_nid overflow"))?;
    let total_inodes = nodes.len() as u64;

    // Populate superblock with deterministic UUID derived from image content pre-UUID hash.
    let pre_hash = blake3::hash(&image);
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&pre_hash.as_bytes()[..16]);

    let sb = &mut image[EROFS_SUPER_OFFSET..EROFS_SUPER_OFFSET + EROFS_SUPER_SIZE];
    sb[0..4].copy_from_slice(&EROFS_SUPER_MAGIC_V1.to_le_bytes());
    sb[4..8].copy_from_slice(&0u32.to_le_bytes());
    sb[8..12].copy_from_slice(&0u32.to_le_bytes());
    sb[12] = 12; // blkszbits = 12 (4096)
    sb[13] = 0;
    sb[14..16].copy_from_slice(&root_nid.to_le_bytes());
    sb[16..24].copy_from_slice(&total_inodes.to_le_bytes());
    sb[24..32].copy_from_slice(&options.mtime_sec.to_le_bytes());
    sb[32..36].copy_from_slice(&0u32.to_le_bytes());
    sb[36..40].copy_from_slice(&total_blocks.to_le_bytes());
    sb[40..44].copy_from_slice(&0u32.to_le_bytes());
    sb[44..48].copy_from_slice(&0u32.to_le_bytes());
    sb[48..64].copy_from_slice(&uuid);
    sb[64..80].copy_from_slice(b"minos-composefs\0");

    Ok((image, total_inodes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn builds_deterministic_erofs_with_inline_small_files_cas_redirects_and_symlinks() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let cas = CasStore::new(tmp.path().join("blobs"));

        let pkg = store_root.join("abc123-hello-1.0");
        fs::create_dir_all(pkg.join("bin")).unwrap();
        fs::create_dir_all(pkg.join("share")).unwrap();

        // Filenames sorting lexicographically before "." (0x2e) and between "." and ".."
        fs::write(pkg.join("share/+plus.txt"), b"plus\n").unwrap();
        fs::write(pkg.join("share/-dash.txt"), b"dash\n").unwrap();
        fs::write(pkg.join("share/.-dotdash.txt"), b"dotdash\n").unwrap();

        // Small file <= 256 bytes -> inlined directly in EROFS metadata
        fs::write(pkg.join("share/version.txt"), b"1.0.0\n").unwrap();

        // Large file > 256 bytes -> written to CAS + trusted.overlay.redirect xattr
        let big_bin = vec![0x7f; 4096];
        fs::write(pkg.join("bin/hello"), &big_bin).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(pkg.join("bin/hello"), fs::Permissions::from_mode(0o755)).unwrap();
        }

        #[cfg(unix)]
        std::os::unix::fs::symlink("hello", pkg.join("bin/hi")).unwrap();

        let opts = ErofsOptions::default();
        let built1 =
            build_erofs_from_store_paths(&store_root, &[pkg.clone()], &cas, &opts).unwrap();
        let built2 = build_erofs_from_store_paths(
            &store_root,
            &[PathBuf::from("/nix/store/abc123-hello-1.0")],
            &cas,
            &opts,
        )
        .unwrap();

        // Byte-for-byte deterministic across invocations and path styles
        assert_eq!(built1.erofs_bytes, built2.erofs_bytes);
        assert_eq!(built1.root_cid, built2.root_cid);
        validate_erofs_superblock(&built1.erofs_bytes).unwrap();

        // Only the large file (> 256 B) should be emitted into external CAS blobs
        assert_eq!(built1.blobs.len(), 1);
        let expected_cid = encode_hex(blake3::hash(&big_bin).as_bytes());
        assert_eq!(built1.blobs[0].cid, expected_cid);
        assert_eq!(built1.blobs[0].size, 4096);

        // Redirect string `/<2-hex>/<cid>` is embedded inside the EROFS xattr table
        let redirect = format!("/{}/{expected_cid}", &expected_cid[..2]);
        assert!(
            built1
                .erofs_bytes
                .windows(redirect.len())
                .any(|w| w == redirect.as_bytes()),
            "EROFS image should contain trusted.overlay.redirect path"
        );
        // Inline small file bytes are embedded directly
        assert!(
            built1
                .erofs_bytes
                .windows(6)
                .any(|w| w == b"1.0.0\n"),
            "EROFS image should contain inlined small file payload"
        );

        let extracted = extract_cas_redirect_cids(&built1.erofs_bytes).unwrap();
        assert_eq!(extracted, BTreeSet::from([expected_cid]));
    }

    #[test]
    fn extract_cas_redirect_cids_and_ingest_heals_corrupted_existing_blob() {
        let tmp = TempDir::new().unwrap();
        let store_root = tmp.path().join("nix/store");
        let cas = CasStore::new(tmp.path().join("blobs"));

        let pkg = store_root.join("xyz999-pkg-1.0");
        fs::create_dir_all(pkg.join("lib")).unwrap();
        let blob_a = vec![0x11; 1024];
        let blob_b = vec![0x22; 2048];
        fs::write(pkg.join("lib/a.bin"), &blob_a).unwrap();
        fs::write(pkg.join("lib/b.bin"), &blob_b).unwrap();

        let cid_a = encode_hex(blake3::hash(&blob_a).as_bytes());
        let cid_b = encode_hex(blake3::hash(&blob_b).as_bytes());

        // Pre-plant a corrupted blob_a at its CAS destination.
        cas.ensure_shard_dirs().unwrap();
        let corrupt_path = cas.blob_path(&cid_a);
        fs::create_dir_all(corrupt_path.parent().unwrap()).unwrap();
        fs::write(&corrupt_path, b"corrupted-preexisting-blob").unwrap();

        let built =
            build_erofs_from_store_paths(&store_root, &[pkg], &cas, &ErofsOptions::default())
                .unwrap();

        // ingest_host_tree must detect the corruption and overwrite with verified bytes.
        assert_eq!(fs::read(&corrupt_path).unwrap(), blob_a);

        // extract_cas_redirect_cids returns the exact set of external CAS CIDs.
        let extracted = extract_cas_redirect_cids(&built.erofs_bytes).unwrap();
        assert_eq!(extracted, BTreeSet::from([cid_a, cid_b]));

        // Strengthened superblock validation rejects out-of-bounds blocks/meta_blkaddr/root_nid.
        let mut bad_blocks = built.erofs_bytes.clone();
        bad_blocks[EROFS_SUPER_OFFSET + 36..EROFS_SUPER_OFFSET + 40]
            .copy_from_slice(&9999u32.to_le_bytes());
        assert!(validate_erofs_superblock(&bad_blocks).is_err());

        let mut bad_meta = built.erofs_bytes.clone();
        bad_meta[EROFS_SUPER_OFFSET + 40..EROFS_SUPER_OFFSET + 44]
            .copy_from_slice(&9999u32.to_le_bytes());
        assert!(validate_erofs_superblock(&bad_meta).is_err());

        let mut bad_root = built.erofs_bytes;
        bad_root[EROFS_SUPER_OFFSET + 14..EROFS_SUPER_OFFSET + 16]
            .copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(validate_erofs_superblock(&bad_root).is_err());
    }
}
