//! Compressed patches for OS update downloads.
//!
//! A patch is one zstd frame that rebuilds a file, using files the client already has as the
//! dictionary. Store blobs are patched from similar blobs of earlier generations, and boot images
//! from the kernel and initrd blobs they embed, so the same bytes are never downloaded twice.
//!
//! The patch list is an unauthenticated hint. Clients check every rebuilt file against its signed
//! BLAKE3 digest and download the whole file when no patch applies.

use crate::initrd::CasStore;
use crate::release::SignedRelease;
use crate::repo::GenerationManifest;
use crate::{BootError, atomic_write_bytes, decode_hex_32, encode_hex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use zstd_safe::{CCtx, CParameter, DCtx};

/// Files smaller than this are sent whole.
const MIN_TARGET_BYTES: u64 = 16 * 1024;
/// Largest file a patch may rebuild, matching the limit on whole-file downloads.
const MAX_TARGET_BYTES: u64 = 512 * 1024 * 1024;
/// Earlier generations to patch from, so a device that skipped one still benefits.
const PRIOR_GENERATIONS: usize = 2;
/// Earlier blobs of similar size to try as the base for each file.
const BASE_CANDIDATES: usize = 4;
const COMPRESSION_LEVEL: i32 = 9;

/// One published patch, listed in [`GenerationManifest::patches`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchEntry {
    /// BLAKE3 digest of the file this patch rebuilds.
    pub target: String,
    pub target_size: u64,
    /// Blobs whose concatenation is the dictionary; empty for plain compression.
    pub bases: Vec<String>,
    /// Size of the patch itself.
    pub size: u64,
}

impl PatchEntry {
    /// Repository path of the patch, which `publish-update.sh` also derives. Fails when a digest
    /// is malformed.
    pub fn rel_path(&self) -> Result<String, BootError> {
        let target = encode_hex(&decode_hex_32(&self.target)?);
        let mut path = format!("patches/{}/{target}", &target[..2]);
        for base in &self.bases {
            path.push('.');
            path.push_str(&encode_hex(&decode_hex_32(base)?)[..16]);
        }
        path.push_str(".zst");
        Ok(path)
    }

    /// Whether every base is in the local store, so the patch can be applied.
    fn is_applicable(&self, cas: &CasStore) -> bool {
        self.target_size <= MAX_TARGET_BYTES
            && self.rel_path().is_ok()
            && self
                .bases
                .iter()
                .all(|base| cas.blob_path(&base.to_ascii_lowercase()).is_file())
    }

    /// Rebuild the target from the patch and the bases in `cas`. The caller checks the digest.
    pub fn apply(&self, cas: &CasStore, patch: &[u8]) -> Result<Vec<u8>, BootError> {
        if self.target_size > MAX_TARGET_BYTES {
            return Err(BootError::ReleaseFormat("patch target is too large".into()));
        }
        decompress(
            &read_bases(cas, &self.bases)?,
            patch,
            self.target_size as usize,
        )
    }
}

/// The smallest patch for `target` that can be applied with the blobs in `cas`.
pub fn best_patch<'a>(
    patches: &'a [PatchEntry],
    target: &str,
    cas: &CasStore,
) -> Option<&'a PatchEntry> {
    patches
        .iter()
        .filter(|p| p.target.eq_ignore_ascii_case(target) && p.size < p.target_size)
        .filter(|p| p.is_applicable(cas))
        .min_by_key(|p| p.size)
}

fn read_bases(cas: &CasStore, bases: &[String]) -> Result<Vec<u8>, BootError> {
    let mut out = Vec::new();
    for base in bases {
        out.extend_from_slice(&cas.read_verified_blob_hex(base)?);
    }
    Ok(out)
}

fn zstd_error(code: usize) -> BootError {
    BootError::ReleaseFormat(format!("zstd: {}", zstd_safe::get_error_name(code)))
}

fn compress(base: &[u8], target: &[u8]) -> Result<Vec<u8>, BootError> {
    // The window has to reach back over the whole dictionary from the end of the target.
    let reach = (base.len() + target.len()).max(1024).next_power_of_two();
    let mut ctx = CCtx::create();
    for param in [
        CParameter::CompressionLevel(COMPRESSION_LEVEL),
        CParameter::EnableLongDistanceMatching(true),
        CParameter::WindowLog(reach.trailing_zeros().min(30)),
    ] {
        ctx.set_parameter(param).map_err(zstd_error)?;
    }
    ctx.ref_prefix(base).map_err(zstd_error)?;
    let mut out = Vec::with_capacity(zstd_safe::compress_bound(target.len()));
    ctx.compress2(&mut out, target).map_err(zstd_error)?;
    Ok(out)
}

/// Decompress into a buffer of exactly `size` bytes, so a hostile patch cannot use more memory.
fn decompress(base: &[u8], patch: &[u8], size: usize) -> Result<Vec<u8>, BootError> {
    let mut out = Vec::new();
    out.try_reserve_exact(size)
        .map_err(|e| BootError::ReleaseFormat(format!("patch target: {e}")))?;
    let mut ctx = DCtx::create();
    ctx.ref_prefix(base).map_err(zstd_error)?;
    ctx.decompress(&mut out, patch).map_err(zstd_error)?;
    if out.len() != size {
        return Err(BootError::ReleaseFormat(
            "patch rebuilt a file of the wrong size".into(),
        ));
    }
    Ok(out)
}

/// Write patches for everything in `manifest` that earlier generations in the repository lack,
/// and for the boot `images`, which are rebuilt from the kernel and initrd they embed.
pub fn publish_patches(
    repo_dir: &Path,
    cas: &CasStore,
    manifest: &GenerationManifest,
    images: &[&[u8]],
) -> Result<Vec<PatchEntry>, BootError> {
    let current: BTreeSet<&str> = manifest.blobs.iter().map(|b| b.cid.as_str()).collect();
    let priors = prior_manifests(repo_dir, manifest.generation, &manifest.arch);
    let prior_cids: Vec<BTreeSet<&str>> = priors
        .iter()
        .map(|m| m.blobs.iter().map(|b| b.cid.as_str()).collect())
        .collect();
    // Blobs an earlier generation had and this one replaced: the likely older versions.
    let replaced: Vec<Vec<_>> = priors
        .iter()
        .map(|m| {
            m.blobs
                .iter()
                .filter(|b| !current.contains(b.cid.as_str()))
                .collect()
        })
        .collect();

    // Patches made for an earlier generation still help devices that skipped it.
    let mut patches: BTreeMap<String, PatchEntry> = BTreeMap::new();
    for patch in priors.iter().flat_map(|m| &m.patches) {
        if current.contains(patch.target.as_str())
            && let Ok(path) = patch.rel_path()
            && repo_dir.join(&path).is_file()
        {
            patches.insert(path, patch.clone());
        }
    }

    let targets: Vec<_> = manifest
        .blobs
        .iter()
        .filter(|b| (MIN_TARGET_BYTES..=MAX_TARGET_BYTES).contains(&b.size))
        .filter(|b| prior_cids.iter().any(|cids| !cids.contains(b.cid.as_str())))
        .collect();
    let next = AtomicUsize::new(0);
    let made = Mutex::new(Vec::new());
    let first_err = Mutex::new(None);
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                while let Some(blob) = targets.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let bases = prior_cids
                        .iter()
                        .zip(&replaced)
                        .filter(|(cids, _)| !cids.contains(blob.cid.as_str()))
                        .map(|(_, old)| {
                            let mut near: Vec<_> = old
                                .iter()
                                .filter(|b| b.size / 2 <= blob.size && blob.size / 2 <= b.size)
                                .collect();
                            near.sort_by_key(|b| (b.size.abs_diff(blob.size), &b.cid));
                            near.truncate(BASE_CANDIDATES);
                            near.into_iter().map(|b| b.cid.as_str()).collect()
                        })
                        .collect();
                    match patch_blob(repo_dir, cas, &blob.cid, bases) {
                        Ok(entries) => made.lock().unwrap().extend(entries),
                        Err(e) => {
                            first_err.lock().unwrap().get_or_insert(e);
                            next.store(targets.len(), Ordering::Relaxed);
                        }
                    }
                }
            });
        }
    });
    if let Some(e) = first_err.into_inner().unwrap() {
        return Err(e);
    }
    let mut made = made.into_inner().unwrap();
    for image in images {
        made.extend(patch_image(repo_dir, cas, &current, image)?);
    }
    for patch in made {
        patches.insert(patch.rel_path()?, patch);
    }
    Ok(patches.into_values().collect())
}

/// Publish a plain compressed copy of a blob, and for each earlier generation the smallest patch
/// from one of its candidate bases, keeping only those that save at least a tenth.
fn patch_blob(
    repo_dir: &Path,
    cas: &CasStore,
    cid: &str,
    bases_per_generation: Vec<Vec<&str>>,
) -> Result<Vec<PatchEntry>, BootError> {
    let target = cas.read_verified_blob_hex(cid)?;
    let mut out = Vec::new();
    let mut limit = target.len() / 10 * 9;
    let plain = compress(&[], &target)?;
    if plain.len() <= limit {
        limit = plain.len() / 10 * 9;
        out.push(write_patch(repo_dir, cid, &target, Vec::new(), &plain)?);
    }
    for bases in bases_per_generation {
        let mut best: Option<(&str, Vec<u8>)> = None;
        for base in bases {
            // Old blobs may be gone from the repository; that must not block a release.
            let Ok(old) = cas.read_verified_blob_hex(base) else {
                continue;
            };
            let patch = compress(&old, &target)?;
            if best.as_ref().is_none_or(|(_, b)| patch.len() < b.len()) {
                best = Some((base, patch));
            }
        }
        if let Some((base, patch)) = best
            && patch.len() <= limit
        {
            out.push(write_patch(
                repo_dir,
                cid,
                &target,
                vec![base.into()],
                &patch,
            )?);
        }
    }
    Ok(out)
}

/// Patch a boot image from the kernel and initrd it embeds, when both are in the same generation.
fn patch_image(
    repo_dir: &Path,
    cas: &CasStore,
    blobs: &BTreeSet<&str>,
    image: &[u8],
) -> Result<Option<PatchEntry>, BootError> {
    let bases: Vec<String> = [&b".linux"[..], b".initrd"]
        .iter()
        .filter_map(|name| pe_section(image, name))
        .map(|data| encode_hex(blake3::hash(data).as_bytes()))
        .filter(|cid| blobs.contains(cid.as_str()))
        .collect();
    if bases.is_empty() {
        return Ok(None);
    }
    let patch = compress(&read_bases(cas, &bases)?, image)?;
    let cid = encode_hex(blake3::hash(image).as_bytes());
    write_patch(repo_dir, &cid, image, bases, &patch).map(Some)
}

fn write_patch(
    repo_dir: &Path,
    target_cid: &str,
    target: &[u8],
    bases: Vec<String>,
    patch: &[u8],
) -> Result<PatchEntry, BootError> {
    let entry = PatchEntry {
        target: target_cid.into(),
        target_size: target.len() as u64,
        bases,
        size: patch.len() as u64,
    };
    atomic_write_bytes(&repo_dir.join(entry.rel_path()?), patch)?;
    Ok(entry)
}

/// Manifests of the latest generations published before `generation`, newest first. Unreadable
/// ones are skipped: patches only save bandwidth and must not block a release.
fn prior_manifests(repo_dir: &Path, generation: u64, arch: &str) -> Vec<GenerationManifest> {
    let Ok(entries) = fs::read_dir(repo_dir.join("releases")) else {
        return Vec::new();
    };
    let mut generations: Vec<u64> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let n = name.to_str()?.strip_prefix("gen-")?.strip_suffix(".json")?;
            n.parse().ok().filter(|&n: &u64| n < generation)
        })
        .collect();
    generations.sort_unstable_by(|a, b| b.cmp(a));
    generations
        .into_iter()
        .filter_map(|n| {
            let raw = fs::read(repo_dir.join(format!("releases/gen-{n}.json"))).ok()?;
            let release: SignedRelease = serde_json::from_slice(&raw).ok()?;
            let root = encode_hex(&release.statement.root_cid);
            let raw = fs::read(repo_dir.join(format!("manifests/{root}.json"))).ok()?;
            let manifest: GenerationManifest = serde_json::from_slice(&raw).ok()?;
            (manifest.arch == arch).then_some(manifest)
        })
        .take(PRIOR_GENERATIONS)
        .collect()
}

/// Contents of a named section of a PE image.
fn pe_section<'a>(image: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(image.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(image.get(at..at + 4)?.try_into().ok()?));
    let pe = u32_at(0x3c)? as usize;
    if image.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let sections = u16_at(pe + 6)? as usize;
    let table = pe + 24 + u16_at(pe + 20)? as usize;
    (0..sections).find_map(|i| {
        let header = table + 40 * i;
        let mut padded = [0u8; 8];
        padded[..name.len()].copy_from_slice(name);
        if image.get(header..header + 8)? != padded {
            return None;
        }
        let size = u32_at(header + 8)?.min(u32_at(header + 16)?) as usize;
        let start = u32_at(header + 20)? as usize;
        image.get(start..start + size)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Bytes zstd cannot compress, different for each seed.
    fn noise(seed: u8, len: usize) -> Vec<u8> {
        let mut out = vec![0; len];
        blake3::Hasher::new_keyed(&[seed; 32])
            .finalize_xof()
            .fill(&mut out);
        out
    }

    #[test]
    fn patch_rebuilds_the_target_and_only_needs_the_change() {
        let base = noise(1, 3 << 20);
        let mut target = base.clone();
        target.splice(1 << 20..(1 << 20) + 10, noise(2, 5000));
        let patch = compress(&base, &target).unwrap();
        assert!(patch.len() < 8000, "{}", patch.len());
        assert_eq!(decompress(&base, &patch, target.len()).unwrap(), target);
    }

    #[test]
    fn decompression_is_bounded_and_rejects_wrong_input() {
        let target = vec![0u8; 1 << 20];
        let patch = compress(&[], &target).unwrap();
        assert!(decompress(&[], &patch, target.len() - 1).is_err());
        assert!(decompress(&[], &patch, target.len() + 1).is_err());
        assert!(decompress(&[], b"not zstd", 100).is_err());
        assert!(decompress(&[], &patch, usize::MAX).is_err());
    }

    #[test]
    fn best_patch_needs_its_bases_and_valid_digests() {
        let tmp = TempDir::new().unwrap();
        let cas = CasStore::new(tmp.path());
        let have = encode_hex(&cas.write_verified_blob(b"base").unwrap());
        let target = "aa".repeat(32);
        let entry = |bases: Vec<String>, size| PatchEntry {
            target: target.clone(),
            target_size: 1000,
            bases,
            size,
        };
        let patches = [
            entry(vec![], 500),
            entry(vec![have], 100),
            entry(vec!["bb".repeat(32)], 10),
            entry(vec!["../../etc/passwd".into()], 5),
        ];
        assert_eq!(best_patch(&patches, &target, &cas).unwrap().size, 100);
        assert_eq!(best_patch(&patches[2..], &target, &cas), None);
        assert_eq!(best_patch(&patches, &"cc".repeat(32), &cas), None);
    }

    #[test]
    fn pe_section_survives_malformed_images() {
        assert_eq!(pe_section(b"MZ", b".linux"), None);
        let mut image = vec![0u8; 200];
        image[0x3c] = 0x40;
        image[0x40..0x44].copy_from_slice(b"PE\0\0");
        image[0x46] = 1;
        image[0x58..0x5e].copy_from_slice(b".linux");
        image[0x60] = 5; // virtual size
        image[0x68] = 8; // raw size
        image[0x6c] = 150; // offset
        image[150..155].copy_from_slice(b"hello");
        assert_eq!(pe_section(&image, b".linux"), Some(&b"hello"[..]));
        assert_eq!(pe_section(&image, b".initrd"), None);
        image[0x6f] = 0xff;
        assert_eq!(pe_section(&image, b".linux"), None);
    }
}
