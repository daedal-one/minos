//! Verified Content-Addressed Storage FUSE server (`@uxp-casd`) for `OverlayFS(os.erofs :: cas)`.
//!
//! Exposes `/mnt/state/cache/uxp/blobs/<00..ff>/<64-hex-cid>` as a read-only 2-level FUSE tree:
//! - Root inode `1`: contains 256 shard directories `"00"`..`"ff"` (`ino = 2..=257`).
//! - Shard directory `2..=257`: contains verified content-addressed files `<64-hex-cid>` (`ino >= 258`).
//!
//! Security & Kernel Invariants:
//! 1. **Fail-Closed BLAKE3 Verification:** Every blob is streamed through BLAKE3 and matched against
//!    its 32-byte CID before exposure (`-EIO` on mismatch).
//! 2. **On-Demand Lazy Hydration:** When `--upstream` sources (LAN UXP peer directories or HTTPS/HTTP
//!    update repositories) are configured, cold blobs missing from local disk are fetched on demand,
//!    BLAKE3-verified, and atomically promoted to `CasStore` before serving.
//! 3. **OverlayFS Compatibility:** `FUSE_GETXATTR` / `FUSE_LISTXATTR` return `-ENODATA` (never
//!    `-ENOSYS`), and `FUSE_FORGET` / `FUSE_BATCH_FORGET` emit no reply.
//! 4. **Zero-Copy On-Disk `FUSE_PASSTHROUGH` + Sealed `memfd` Fallback:** Negotiates
//!    `FUSE_PASSTHROUGH` (`max_stack_depth = 1`) on Linux >= 6.9 and registers verified read-only
//!    on-disk XFS backing FDs directly across files of any size (zero anonymous RAM duplication,
//!    shared XFS page cache, userspace FD closed once registered in the kernel IDR). Automatically
//!    falls back to write/resize-sealed `memfd`s (`<= 16 MiB`, 256 MiB budget) when the store root
//!    itself sits on a stacked filesystem (`s_stack_depth >= 1`), and to `pread` (`FUSE_READ`) on
//!    older kernels.

use crate::initrd::CasStore;
use crate::{BootError, decode_hex_32, encode_hex};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, Weak};
use std::time::UNIX_EPOCH;

pub const ROOT_INO: u64 = 1;
pub const SHARD_INO_BASE: u64 = 2; // 2..=257 => shards 0x00..=0xff
pub const FIRST_BLOB_INO: u64 = 258;
pub const MAX_SEALED_MEMFD_BYTES: u64 = 16 * 1024 * 1024;
/// Retain up to 32,768 verified kernel `BackingId` registrations across `FUSE_RELEASE`
/// (covers an entire desktop `/nix/store` + font/icon/library working set with zero `memfd` RAM).
pub const DEFAULT_PASSTHROUGH_CACHE_MAX_ENTRIES: usize = 32_768;
/// Anonymous `shmem` budget used ONLY when on-disk passthrough registration fails (e.g. nested
/// container `OverlayFS` with `s_stack_depth >= 1`) and `@uxp-casd` falls back to sealed `memfd`s.
pub const DEFAULT_PASSTHROUGH_CACHE_MAX_MEMFD_BYTES: u64 = 256 * 1024 * 1024;

pub const FOPEN_KEEP_CACHE: u32 = 1 << 1;
pub const FOPEN_PASSTHROUGH: u32 = 1 << 7;

/// Encode the successful `FUSE_LISTXATTR` payload for an inode with no xattrs:
/// - `size == 0` (`fuse_getxattr_in.size == 0`) returns `fuse_getxattr_out { size: 0, padding: 0 }` (8 zero bytes).
/// - `size > 0` returns an empty byte list (`&[]`, 0 bytes).
pub fn encode_empty_listxattr_reply(body: &[u8]) -> &'static [u8] {
    let req_size = if body.len() >= 4 {
        u32::from_ne_bytes(body[0..4].try_into().unwrap())
    } else {
        0
    };
    if req_size == 0 { &[0u8; 8] } else { &[] }
}

/// Shared kernel passthrough backing registration for a single FUSE inode.
///
/// Linux `fuse_inode_uncached_io_start` (`fs/fuse/iomode.c`) requires all concurrent opens of the
/// same FUSE inode to share a single `struct fuse_backing` (`backing_id`), failing with `-EBUSY`
/// (`-EIO`) if two concurrent opens supply different `backing_id`s.
///
/// Once `FUSE_DEV_IOC_BACKING_OPEN` succeeds, the kernel pins its own `struct file` reference inside
/// `fc->backing_files` until `FUSE_DEV_IOC_BACKING_CLOSE`, so `@uxp-casd` drops its userspace `File`
/// descriptor immediately instead of holding thousands of open FDs in userspace.
pub struct SharedPassthroughBacking<C: Fn(i32) + Send + Sync = Box<dyn Fn(i32) + Send + Sync>> {
    pub backing_id: i32,
    on_close: C,
}

impl<C: Fn(i32) + Send + Sync> Drop for SharedPassthroughBacking<C> {
    fn drop(&mut self) {
        (self.on_close)(self.backing_id);
    }
}

pub enum CasOpenMode<C: Fn(i32) + Send + Sync> {
    Passthrough(Arc<SharedPassthroughBacking<C>>),
    Direct(File),
}

impl<C: Fn(i32) + Send + Sync> CasOpenMode<C> {
    pub fn open_flags(&self) -> u32 {
        match self {
            // Linux `fuse_file_passthrough_open` rejects `FOPEN_KEEP_CACHE | FOPEN_PASSTHROUGH`
            // (`0x82`) with `-EINVAL` -> `-EIO`; passthrough opens must set `FOPEN_PASSTHROUGH`
            // without `FOPEN_KEEP_CACHE`.
            Self::Passthrough(_) => FOPEN_PASSTHROUGH,
            Self::Direct(_) => FOPEN_KEEP_CACHE,
        }
    }

    pub fn backing_id(&self) -> i32 {
        match self {
            Self::Passthrough(b) => b.backing_id,
            Self::Direct(_) => 0,
        }
    }

    pub fn direct_file(&self) -> Option<&File> {
        match self {
            Self::Passthrough(_) => None,
            Self::Direct(f) => Some(f),
        }
    }
}

type InodeSlot<C> = Arc<Mutex<Weak<SharedPassthroughBacking<C>>>>;

struct CachedPassthrough<C: Fn(i32) + Send + Sync> {
    backing: Arc<SharedPassthroughBacking<C>>,
    memfd_bytes: u64,
    seq: u64,
}

struct PassthroughLru<C: Fn(i32) + Send + Sync> {
    max_entries: usize,
    max_memfd_bytes: u64,
    total_memfd_bytes: u64,
    next_seq: u64,
    entries: HashMap<u64, CachedPassthrough<C>>,
    order: VecDeque<(u64, u64)>,
}

impl<C: Fn(i32) + Send + Sync> PassthroughLru<C> {
    fn new(max_entries: usize, max_memfd_bytes: u64) -> Self {
        Self {
            max_entries,
            max_memfd_bytes,
            total_memfd_bytes: 0,
            next_seq: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn enabled(&self) -> bool {
        self.max_entries > 0
    }

    fn touch(&mut self, nodeid: u64) {
        if !self.enabled() {
            return;
        }
        if let Some(entry) = self.entries.get_mut(&nodeid) {
            self.next_seq = self.next_seq.wrapping_add(1);
            let seq = self.next_seq;
            entry.seq = seq;
            self.order.push_back((nodeid, seq));
            self.compact_if_needed();
        }
    }

    fn insert(
        &mut self,
        nodeid: u64,
        backing: Arc<SharedPassthroughBacking<C>>,
        memfd_bytes: u64,
    ) -> Vec<Arc<SharedPassthroughBacking<C>>> {
        let mut evicted = Vec::new();
        if !self.enabled() || memfd_bytes > self.max_memfd_bytes {
            return evicted;
        }

        self.next_seq = self.next_seq.wrapping_add(1);
        let seq = self.next_seq;
        if let Some(prev) = self.entries.insert(
            nodeid,
            CachedPassthrough {
                backing,
                memfd_bytes,
                seq,
            },
        ) {
            self.total_memfd_bytes = self.total_memfd_bytes.saturating_sub(prev.memfd_bytes);
            evicted.push(prev.backing);
        }
        self.total_memfd_bytes = self.total_memfd_bytes.saturating_add(memfd_bytes);
        self.order.push_back((nodeid, seq));

        while self.entries.len() > self.max_entries || self.total_memfd_bytes > self.max_memfd_bytes
        {
            let Some((cand_ino, cand_seq)) = self.order.pop_front() else {
                break;
            };
            if self
                .entries
                .get(&cand_ino)
                .is_some_and(|e| e.seq == cand_seq)
                && let Some(removed) = self.entries.remove(&cand_ino)
            {
                self.total_memfd_bytes =
                    self.total_memfd_bytes.saturating_sub(removed.memfd_bytes);
                evicted.push(removed.backing);
            }
        }
        self.compact_if_needed();
        evicted
    }

    fn compact_if_needed(&mut self) {
        let threshold = self.max_entries.saturating_mul(4).max(64);
        if self.order.len() <= threshold {
            return;
        }
        self.order
            .retain(|(ino, seq)| self.entries.get(ino).is_some_and(|e| e.seq == *seq));
    }
}

/// Per-inode pool coordinating shared `FOPEN_PASSTHROUGH` registrations across concurrent opens,
/// with an optional bounded LRU cache keeping warm verified `memfd`/XFS backings alive across
/// `FUSE_RELEASE` so repeated opens avoid re-hashing and re-copying blobs.
pub struct InodePassthroughPool<C: Fn(i32) + Send + Sync> {
    slots: Mutex<HashMap<u64, InodeSlot<C>>>,
    cache: Mutex<PassthroughLru<C>>,
}

impl<C: Fn(i32) + Send + Sync> Default for InodePassthroughPool<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C: Fn(i32) + Send + Sync> InodePassthroughPool<C> {
    /// Create an uncached pool where passthrough backings are released as soon as the last open
    /// handle closes.
    pub fn new() -> Self {
        Self::with_cache_limits(0, 0)
    }

    /// Create a pool with a bounded LRU cache retaining up to `max_entries` verified passthrough
    /// backings and at most `max_memfd_bytes` of sealed `memfd` memory across `FUSE_RELEASE`.
    pub fn with_cache_limits(max_entries: usize, max_memfd_bytes: u64) -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
            cache: Mutex::new(PassthroughLru::new(max_entries, max_memfd_bytes)),
        }
    }

    /// Clear all cached passthrough backings (dropping them outside the cache lock).
    pub fn clear_cache(&self) {
        let evicted: Vec<Arc<SharedPassthroughBacking<C>>> = {
            let mut lru = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            lru.order.clear();
            lru.total_memfd_bytes = 0;
            lru.entries.drain().map(|(_, v)| v.backing).collect()
        };
        drop(evicted);
    }

    /// Acquire or create an open handle for `nodeid`, invoking `insert_handle` while still holding
    /// the per-inode lock so concurrent openers never race against `FUSE_RELEASE` handle removal.
    pub fn acquire_or_open<O, R, F>(
        &self,
        nodeid: u64,
        open_file: O,
        register_passthrough: R,
        make_closer: impl FnOnce() -> C,
        insert_handle: F,
    ) -> Result<(u32, i32), BootError>
    where
        O: FnOnce() -> Result<File, BootError>,
        R: FnOnce(&File) -> Option<i32>,
        F: FnOnce(CasOpenMode<C>),
    {
        self.acquire_or_open_with_budget(
            nodeid,
            0,
            open_file,
            register_passthrough,
            make_closer,
            insert_handle,
        )
    }

    /// Variant of `acquire_or_open` accounting `memfd_bytes` toward the pool's LRU memory budget
    /// (`0` for direct XFS backing FDs that reuse the kernel page cache without `memfd` RAM).
    pub fn acquire_or_open_with_budget<O, R, F>(
        &self,
        nodeid: u64,
        memfd_bytes: u64,
        open_file: O,
        register_passthrough: R,
        make_closer: impl FnOnce() -> C,
        insert_handle: F,
    ) -> Result<(u32, i32), BootError>
    where
        O: FnOnce() -> Result<File, BootError>,
        R: FnOnce(&File) -> Option<i32>,
        F: FnOnce(CasOpenMode<C>),
    {
        let mut reg_once = Some(register_passthrough);
        self.acquire_or_open_inner(
            nodeid,
            memfd_bytes,
            open_file,
            || Ok(None),
            |f| reg_once.take().and_then(|r| r(f)),
            make_closer,
            insert_handle,
        )
        .map(|(flags, bid, _)| (flags, bid))
    }

    /// Primary direct on-disk `FUSE_PASSTHROUGH` acquisition (`0` `memfd` RAM budget) with automatic
    /// fallback to a sealed `memfd` (`memfd_bytes`) when the kernel rejects the on-disk FD (e.g.
    /// nested container `OverlayFS` with `s_stack_depth >= 1`), and final fallback to `Direct`.
    pub fn acquire_or_open_with_memfd_fallback<O, M, R, F>(
        &self,
        nodeid: u64,
        open_disk_file: O,
        open_memfd_fallback: M,
        register_passthrough: R,
        make_closer: impl FnOnce() -> C,
        insert_handle: F,
    ) -> Result<(u32, i32, bool), BootError>
    where
        O: FnOnce() -> Result<File, BootError>,
        M: FnOnce() -> Result<Option<(File, u64)>, BootError>,
        R: FnMut(&File) -> Option<i32>,
        F: FnOnce(CasOpenMode<C>),
    {
        self.acquire_or_open_inner(
            nodeid,
            0,
            open_disk_file,
            open_memfd_fallback,
            register_passthrough,
            make_closer,
            insert_handle,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn acquire_or_open_inner<O, M, R, F>(
        &self,
        nodeid: u64,
        primary_budget: u64,
        open_disk_file: O,
        open_memfd_fallback: M,
        mut register_passthrough: R,
        make_closer: impl FnOnce() -> C,
        insert_handle: F,
    ) -> Result<(u32, i32, bool), BootError>
    where
        O: FnOnce() -> Result<File, BootError>,
        M: FnOnce() -> Result<Option<(File, u64)>, BootError>,
        R: FnMut(&File) -> Option<i32>,
        F: FnOnce(CasOpenMode<C>),
    {
        let slot = {
            let mut map = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(
                map.entry(nodeid)
                    .or_insert_with(|| Arc::new(Mutex::new(Weak::new()))),
            )
        };
        let mut slot_guard = slot.lock().unwrap_or_else(|e| e.into_inner());

        if let Some(shared) = slot_guard.upgrade() {
            let mode = CasOpenMode::Passthrough(shared);
            let flags = mode.open_flags();
            let bid = mode.backing_id();
            insert_handle(mode);
            drop(slot_guard);
            self.cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .touch(nodeid);
            return Ok((flags, bid, false));
        }

        let disk_file = open_disk_file()?;
        if let Some(bid) = register_passthrough(&disk_file) {
            // Kernel `struct fuse_backing` now pins `disk_file`'s underlying `struct file`;
            // close our userspace FD immediately so `@uxp-casd` holds zero FDs per cached blob.
            drop(disk_file);
            let shared = Arc::new(SharedPassthroughBacking {
                backing_id: bid,
                on_close: make_closer(),
            });
            *slot_guard = Arc::downgrade(&shared);
            let cached_ref = Arc::clone(&shared);
            let mode = CasOpenMode::Passthrough(shared);
            let flags = mode.open_flags();
            insert_handle(mode);
            drop(slot_guard);

            let evicted = self
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(nodeid, cached_ref, primary_budget);
            drop(evicted);

            return Ok((flags, bid, false));
        }

        // On-disk FD rejected (e.g. stacked container filesystem): try depth-0 sealed `memfd`.
        if let Some((mem_file, memfd_bytes)) = open_memfd_fallback()?
            && let Some(bid) = register_passthrough(&mem_file)
        {
            drop(mem_file);
            drop(disk_file);
            let shared = Arc::new(SharedPassthroughBacking {
                backing_id: bid,
                on_close: make_closer(),
            });
            *slot_guard = Arc::downgrade(&shared);
            let cached_ref = Arc::clone(&shared);
            let mode = CasOpenMode::Passthrough(shared);
            let flags = mode.open_flags();
            insert_handle(mode);
            drop(slot_guard);

            let evicted = self
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(nodeid, cached_ref, memfd_bytes);
            drop(evicted);

            return Ok((flags, bid, true));
        }

        let mode = CasOpenMode::Direct(disk_file);
        let flags = mode.open_flags();
        insert_handle(mode);
        Ok((flags, 0, false))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VerifiedFileStamp {
    size: u64,
    mtime_sec: u64,
    mtime_nsec: u32,
    dev: u64,
    disk_ino: u64,
}

#[derive(Debug, Clone)]
pub struct VerifiedBlobEntry {
    pub ino: u64,
    pub cid: [u8; 32],
    pub cid_hex: String,
    pub path: PathBuf,
    pub size: u64,
    mtime_sec: u64,
    mtime_nsec: u32,
}

#[derive(Debug, Default)]
struct ResolverIndex {
    next_ino: u64,
    by_cid: HashMap<[u8; 32], u64>,
    by_ino: HashMap<u64, VerifiedBlobEntry>,
    verified_stamps: HashMap<u64, VerifiedFileStamp>,
}

/// Cross-platform CAS resolver backing `@uxp-casd`.
pub struct CasResolver {
    pub store: CasStore,
    pub upstreams: Vec<String>,
    index: Mutex<ResolverIndex>,
}

impl CasResolver {
    pub fn new(store: CasStore, upstreams: Vec<String>) -> Self {
        Self {
            store,
            upstreams,
            index: Mutex::new(ResolverIndex {
                next_ino: FIRST_BLOB_INO,
                by_cid: HashMap::new(),
                by_ino: HashMap::new(),
                verified_stamps: HashMap::new(),
            }),
        }
    }

    /// Parse a 2-character hex shard directory name (`"00"`..`"ff"`) into `0..=255`.
    pub fn parse_shard_name(name: &str) -> Option<u8> {
        if name.len() != 2 {
            return None;
        }
        u8::from_str_radix(name, 16).ok()
    }

    pub fn shard_to_ino(shard: u8) -> u64 {
        SHARD_INO_BASE + u64::from(shard)
    }

    pub fn ino_to_shard(ino: u64) -> Option<u8> {
        if (SHARD_INO_BASE..SHARD_INO_BASE + 256).contains(&ino) {
            Some((ino - SHARD_INO_BASE) as u8)
        } else {
            None
        }
    }

    pub fn get_by_ino(&self, ino: u64) -> Option<VerifiedBlobEntry> {
        let index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        index.by_ino.get(&ino).cloned()
    }

    /// Assign or return the stable inode number for `cid`.
    pub fn intern_blob_ino(&self, cid: [u8; 32]) -> u64 {
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        intern_blob_ino_locked(&mut index, cid)
    }

    /// Fast-path metadata resolution for `FUSE_LOOKUP` that avoids streaming BLAKE3 verification
    /// on stat/lookup. Upstream hydration still BLAKE3-verifies cold blobs before promotion, and
    /// `FUSE_OPEN` always verifies BLAKE3 before exposing any file bytes or passthrough FD.
    pub fn lookup_blob_metadata(
        &self,
        expected_shard: u8,
        name: &str,
    ) -> Result<Option<VerifiedBlobEntry>, BootError> {
        if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let cid = match decode_hex_32(name) {
            Ok(c) => c,
            Err(_) => return Ok(None),
        };
        if cid[0] != expected_shard {
            return Ok(None);
        }

        {
            let index = self.index.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(&ino) = index.by_cid.get(&cid)
                && let Some(existing) = index.by_ino.get(&ino)
            {
                return Ok(Some(existing.clone()));
            }
        }

        let cid_hex = encode_hex(&cid);
        let path = self.store.blob_path(&cid_hex);

        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if self.upstreams.is_empty() {
                    return Ok(None);
                }
                self.try_hydrate_from_upstreams(&cid, &cid_hex)?;
                match fs::metadata(&path) {
                    Ok(m) => m,
                    Err(e2) if e2.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(e2) => return Err(BootError::io(&path, e2)),
                }
            }
            Err(e) => return Err(BootError::io(&path, e)),
        };

        let (mtime_sec, mtime_nsec) = file_mtime(&meta);
        let size = meta.len();

        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let ino = intern_blob_ino_locked(&mut index, cid);
        let entry = VerifiedBlobEntry {
            ino,
            cid,
            cid_hex,
            path,
            size,
            mtime_sec,
            mtime_nsec,
        };
        index.by_ino.insert(ino, entry.clone());
        Ok(Some(entry))
    }

    /// Resolve, verify (or lazily fetch + verify), and cache a blob under `expected_shard`.
    ///
    /// Upstream hydration and streaming BLAKE3 verification run without holding `self.index` so
    /// slow cold fetches never stall concurrent warm `/nix/store` lookups.
    pub fn lookup_blob(
        &self,
        expected_shard: u8,
        name: &str,
    ) -> Result<Option<VerifiedBlobEntry>, BootError> {
        if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let cid = match decode_hex_32(name) {
            Ok(c) => c,
            Err(_) => return Ok(None),
        };
        if cid[0] != expected_shard {
            return Ok(None);
        }
        let cid_hex = encode_hex(&cid);
        let path = self.store.blob_path(&cid_hex);

        if !path.exists() && !self.upstreams.is_empty() {
            self.try_hydrate_from_upstreams(&cid, &cid_hex)?;
        }

        if !path.exists() {
            return Ok(None);
        }

        let meta = fs::metadata(&path).map_err(|e| BootError::io(&path, e))?;
        let (mtime_sec, mtime_nsec) = file_mtime(&meta);
        let size = meta.len();

        {
            let index = self.index.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(&ino) = index.by_cid.get(&cid)
                && let Some(existing) = index.by_ino.get(&ino)
                && existing.size == size
                && existing.mtime_sec == mtime_sec
                && existing.mtime_nsec == mtime_nsec
            {
                return Ok(Some(existing.clone()));
            }
        }

        // Stream-verify BLAKE3 digest outside the lock so large blobs / slow disks never spike
        // initrd RAM or block warm cached lookups.
        let mut verified_file = File::open(&path).map_err(|e| BootError::io(&path, e))?;
        verify_file_digest_matches(&mut verified_file, &path, &cid, &cid_hex)?;
        let verified_meta = verified_file
            .metadata()
            .map_err(|e| BootError::io(&path, e))?;
        let stamp = file_stamp(&verified_meta);

        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let ino = intern_blob_ino_locked(&mut index, cid);

        let entry = VerifiedBlobEntry {
            ino,
            cid,
            cid_hex,
            path,
            size: stamp.size,
            mtime_sec: stamp.mtime_sec,
            mtime_nsec: stamp.mtime_nsec,
        };
        index.by_ino.insert(ino, entry.clone());
        index.verified_stamps.insert(ino, stamp);
        Ok(Some(entry))
    }

    /// Open an on-disk backing `File` for `blob`, hardening permissions to read-only (`0444`) when
    /// running as `root` and reusing a cached `(dev, disk_ino, size, mtime)` verification stamp when
    /// the opened FD matches an already-verified inode from this boot session.
    pub fn open_verified_disk_blob(&self, blob: &VerifiedBlobEntry) -> Result<File, BootError> {
        let mut file = File::open(&blob.path).map_err(|e| BootError::io(&blob.path, e))?;
        harden_readonly_if_root(&file);
        let meta = file.metadata().map_err(|e| BootError::io(&blob.path, e))?;
        let stamp = file_stamp(&meta);

        {
            let index = self.index.lock().unwrap_or_else(|e| e.into_inner());
            if index.verified_stamps.get(&blob.ino) == Some(&stamp) {
                return Ok(file);
            }
        }

        verify_file_digest_matches(&mut file, &blob.path, &blob.cid, &blob.cid_hex)?;
        file.seek(SeekFrom::Start(0))
            .map_err(|e| BootError::io(&blob.path, e))?;
        let post_meta = file.metadata().map_err(|e| BootError::io(&blob.path, e))?;
        let post_stamp = file_stamp(&post_meta);

        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        index.verified_stamps.insert(blob.ino, post_stamp);
        Ok(file)
    }

    fn try_hydrate_from_upstreams(
        &self,
        expected_cid: &[u8; 32],
        cid_hex: &str,
    ) -> Result<bool, BootError> {
        let rel = format!("blobs/{}/{cid_hex}", &cid_hex[..2]);
        for upstream in &self.upstreams {
            if let Ok(bytes) = fetch_upstream_object(upstream, &rel) {
                let actual = *blake3::hash(&bytes).as_bytes();
                if &actual == expected_cid {
                    self.store.write_verified_blob(&bytes)?;
                    return Ok(true);
                }
                tracing::warn!(
                    upstream = %upstream,
                    cid = %cid_hex,
                    "discarded upstream blob failing BLAKE3 verification"
                );
            }
        }
        Ok(false)
    }
}

fn intern_blob_ino_locked(index: &mut ResolverIndex, cid: [u8; 32]) -> u64 {
    if let Some(&existing_ino) = index.by_cid.get(&cid) {
        existing_ino
    } else {
        let assigned = index.next_ino;
        index.next_ino += 1;
        index.by_cid.insert(cid, assigned);
        assigned
    }
}

fn file_mtime(meta: &fs::Metadata) -> (u64, u32) {
    match meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
        Some(d) => (d.as_secs(), d.subsec_nanos()),
        None => (0, 0),
    }
}

fn file_stamp(meta: &fs::Metadata) -> VerifiedFileStamp {
    let (mtime_sec, mtime_nsec) = file_mtime(meta);
    #[cfg(unix)]
    let (dev, disk_ino) = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let (dev, disk_ino) = (0, 0);
    VerifiedFileStamp {
        size: meta.len(),
        mtime_sec,
        mtime_nsec,
        dev,
        disk_ino,
    }
}

/// When `@uxp-casd` runs as `root` (`euid == 0`), strip any write permission bits on the CAS blob
/// inode before exposing it via direct `FUSE_PASSTHROUGH` (`atomic_write_bytes` replaces via
/// `rename()` and GC removes via `unlink()`, neither of which requires write bits on the blob).
fn harden_readonly_if_root(file: &File) {
    #[cfg(unix)]
    unsafe {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::io::AsRawFd;
        if libc::geteuid() == 0
            && let Ok(meta) = file.metadata()
        {
            let mode = meta.mode() & 0o7777;
            if (mode & 0o222) != 0 {
                let _ = libc::fchmod(file.as_raw_fd(), (mode & !0o222) as libc::mode_t);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = file;
}

/// Stream-verify an already-opened file against its expected 32-byte BLAKE3 CID.
pub fn verify_file_digest_matches(
    file: &mut File,
    path: &Path,
    expected_cid: &[u8; 32],
    cid_hex: &str,
) -> Result<u64, BootError> {
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::io::AsRawFd;
        let _ = libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_SEQUENTIAL);
    }

    let mut hasher = blake3::Hasher::new();
    let mut total = 0u64;
    let hint_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if hint_len > 64 * 1024 {
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = file.read(&mut buf).map_err(|e| BootError::io(path, e))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            total += n as u64;
        }
    } else {
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf).map_err(|e| BootError::io(path, e))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            total += n as u64;
        }
    }
    if hasher.finalize().as_bytes() != expected_cid {
        return Err(BootError::IntegrityMismatch {
            cid: cid_hex.to_string(),
        });
    }
    Ok(total)
}

/// Stream-verify a file on disk against its expected 32-byte BLAKE3 CID using 64 KiB buffers.
pub fn verify_blob_file_streaming(
    path: &Path,
    expected_cid: &[u8; 32],
    cid_hex: &str,
) -> Result<u64, BootError> {
    let mut file = File::open(path).map_err(|e| BootError::io(path, e))?;
    verify_file_digest_matches(&mut file, path, expected_cid, cid_hex)
}

/// Open a backing `File` for a verified blob entry, always re-verifying its BLAKE3 digest on open.
///
/// For blobs `<= MAX_SEALED_MEMFD_BYTES` on Linux when `use_sealed_memfd` is enabled, copies into
/// a sealed `memfd` and fails closed on `IntegrityMismatch` or I/O errors (falling back to
/// verified direct `File` open only if `memfd_create` itself returns `ENOSYS`).
pub fn open_verified_backing_file(
    blob: &VerifiedBlobEntry,
    use_sealed_memfd: bool,
) -> Result<File, BootError> {
    #[cfg(target_os = "linux")]
    if use_sealed_memfd && blob.size <= MAX_SEALED_MEMFD_BYTES {
        match linux_fuse::create_sealed_memfd(blob) {
            Ok(mem_file) => return Ok(mem_file),
            Err(BootError::Io { path, source })
                if path == Path::new("memfd_create")
                    && source.raw_os_error() == Some(libc::ENOSYS) => {}
            Err(err) => return Err(err),
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = use_sealed_memfd;

    open_and_verify_backing_file(blob)
}

fn open_and_verify_backing_file(blob: &VerifiedBlobEntry) -> Result<File, BootError> {
    let mut file = File::open(&blob.path).map_err(|e| BootError::io(&blob.path, e))?;
    verify_file_digest_matches(&mut file, &blob.path, &blob.cid, &blob.cid_hex)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| BootError::io(&blob.path, e))?;
    Ok(file)
}

/// Collect `FUSE_READDIR` entries for `nodeid`, interning blob inodes in `resolver` so
/// `d_ino == st_ino` across `FUSE_READDIR` and `FUSE_LOOKUP`.
pub fn build_readdir_entries(resolver: &CasResolver, nodeid: u64) -> Vec<(u64, u32, String)> {
    let mut out = Vec::new();
    if nodeid == ROOT_INO {
        out.push((ROOT_INO, libc::DT_DIR as u32, ".".into()));
        out.push((ROOT_INO, libc::DT_DIR as u32, "..".into()));
        for shard in 0u8..=255 {
            out.push((
                CasResolver::shard_to_ino(shard),
                libc::DT_DIR as u32,
                format!("{shard:02x}"),
            ));
        }
    } else if let Some(shard) = CasResolver::ino_to_shard(nodeid) {
        out.push((nodeid, libc::DT_DIR as u32, ".".into()));
        out.push((ROOT_INO, libc::DT_DIR as u32, "..".into()));
        let shard_dir = resolver.store.blobs_dir.join(format!("{shard:02x}"));
        if let Ok(rd) = fs::read_dir(shard_dir) {
            let mut names: Vec<String> = rd
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .collect();
            names.sort();
            for name in names {
                if let Ok(cid) = decode_hex_32(&name)
                    && cid[0] == shard
                {
                    let ino = resolver.intern_blob_ino(cid);
                    out.push((ino, libc::DT_REG as u32, name));
                }
            }
        }
    }
    out
}

/// Optional progress callback `(bytes_done, total_bytes_if_known)` invoked during large object fetches.
pub type FetchProgressFn<'a> = &'a (dyn Fn(u64, Option<u64>) + Send + Sync);

/// Fetch a relative repository path (e.g. `channels/x86_64-linux/stable.json` or `blobs/ab/<cid>`)
/// from a live `uxp-agent` control socket (`uxp-sock://<sock>::home/<prefix>` or
/// `uxp-sock://<sock>::peer/<peer>/<prefix>`), an HTTPS URL (`http://` requires
/// `UXP_CAS_ALLOW_INSECURE_HTTP=1`), a mounted `/uxp` path, or a local directory.
pub fn fetch_upstream_object(source: &str, rel_path: &str) -> Result<Vec<u8>, BootError> {
    fetch_upstream_object_with_progress(source, rel_path, None)
}

/// Fetch a relative repository path while reporting live byte progress via `on_progress`.
pub fn fetch_upstream_object_with_progress(
    source: &str,
    rel_path: &str,
    on_progress: Option<FetchProgressFn<'_>>,
) -> Result<Vec<u8>, BootError> {
    let allow_insecure = std::env::var("UXP_CAS_ALLOW_INSECURE_HTTP")
        .ok()
        .as_deref()
        == Some("1");
    fetch_upstream_object_with_options_and_progress(source, rel_path, allow_insecure, on_progress)
}

/// Variant of `fetch_upstream_object` accepting an explicit insecure-HTTP override for tests.
pub fn fetch_upstream_object_with_options(
    source: &str,
    rel_path: &str,
    allow_insecure_http: bool,
) -> Result<Vec<u8>, BootError> {
    fetch_upstream_object_with_options_and_progress(source, rel_path, allow_insecure_http, None)
}

/// Fast-failing probe variant of [`fetch_upstream_object`] for small channel metadata
/// (`channels/<arch>/<channel>.json`): uses a 10s read timeout and single attempt so
/// unreachable/offline sources don't stall startup for minutes.
pub fn probe_upstream_object(source: &str, rel_path: &str) -> Result<Vec<u8>, BootError> {
    let allow_insecure = std::env::var_os("UXP_CAS_ALLOW_INSECURE_HTTP")
        .is_some_and(|v| v == "1" || v == "true");
    let trimmed = source.trim().trim_end_matches('/');
    let clean_rel = rel_path.trim_start_matches('/');

    if let Some(rest) = trimmed.strip_prefix("uxp-sock://") {
        return probe_via_uxp_agent_socket(rest, clean_rel);
    }
    fetch_upstream_object_with_options_and_progress(source, rel_path, allow_insecure, None)
}

#[cfg(unix)]
fn probe_via_uxp_agent_socket(spec: &str, clean_rel: &str) -> Result<Vec<u8>, BootError> {
    use std::os::unix::fs::FileTypeExt;
    use std::time::Duration;

    let (sock_str, target) = spec
        .split_once("::")
        .ok_or_else(|| BootError::Cmdline(format!("malformed uxp-sock source {spec:?}")))?;
    let sock_path = Path::new(sock_str);
    let sock_meta = fs::symlink_metadata(sock_path).map_err(|e| BootError::io(sock_path, e))?;
    if !sock_meta.file_type().is_socket() {
        return Err(BootError::Command(format!(
            "refusing non-socket uxp-agent path {}",
            sock_path.display()
        )));
    }

    let parsed_target = parse_uxp_sock_target(target, clean_rel)?;
    let (mut stream, mut reader) =
        connect_uxp_socket_pair_with_timeout(sock_path, Duration::from_secs(10))?;
    let (chunk0, _) = fetch_single_uxp_chunk_with_retries(
        &mut stream,
        &mut reader,
        sock_path,
        &parsed_target,
        clean_rel,
        0,
        UXP_FETCH_CHUNK_BYTES,
        1,
    )?;
    Ok(chunk0)
}

#[cfg(not(unix))]
fn probe_via_uxp_agent_socket(_spec: &str, _clean_rel: &str) -> Result<Vec<u8>, BootError> {
    Err(BootError::Cmdline(
        "uxp-sock:// sources are only supported on Unix".into(),
    ))
}

pub fn fetch_upstream_object_with_options_and_progress(
    source: &str,
    rel_path: &str,
    allow_insecure_http: bool,
    on_progress: Option<FetchProgressFn<'_>>,
) -> Result<Vec<u8>, BootError> {
    let trimmed = source.trim().trim_end_matches('/');
    let clean_rel = rel_path.trim_start_matches('/');

    if let Some(rest) = trimmed.strip_prefix("uxp-sock://") {
        return fetch_via_uxp_agent_socket_with_progress(rest, clean_rel, on_progress);
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") && !allow_insecure_http {
        return Err(BootError::Cmdline(format!(
            "refusing insecure http:// upstream URL {trimmed:?}; use https:// or set UXP_CAS_ALLOW_INSECURE_HTTP=1"
        )));
    }

    if lower.starts_with("https://") || lower.starts_with("http://") {
        let url = format!("{trimmed}/{clean_rel}");
        let proto = if allow_insecure_http {
            "=http,https"
        } else {
            "=https"
        };
        let out = Command::new("curl")
            .args([
                "-fsSL",
                "--proto",
                proto,
                "--proto-redir",
                proto,
                "--connect-timeout",
                "10",
                // Give up on a stalled download, not on a large file over a slow line.
                "--speed-limit",
                "1000",
                "--speed-time",
                "30",
                "--max-filesize",
                "536870912",
                "--retry",
                "1",
                &url,
            ])
            .output()
            .map_err(|e| BootError::Command(format!("failed to invoke curl for {url}: {e}")))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(BootError::Command(format!(
                "HTTP fetch failed for {url}: {}",
                stderr.trim()
            )));
        }
        if let Some(cb) = on_progress {
            let n = out.stdout.len() as u64;
            cb(n, Some(n));
        }
        return Ok(out.stdout);
    }

    let local_base = if let Some(rest) = trimmed.strip_prefix("file://") {
        PathBuf::from(rest)
    } else {
        PathBuf::from(trimmed)
    };
    let full = local_base.join(clean_rel);
    if let Some(cb) = on_progress {
        let mut f = File::open(&full).map_err(|e| BootError::io(&full, e))?;
        let total = f.metadata().ok().map(|m| m.len());
        let cap = total.and_then(|t| usize::try_from(t).ok()).unwrap_or(0);
        let mut out = Vec::with_capacity(cap);
        let mut buf = vec![0u8; 2 * 1024 * 1024];
        loop {
            let n = f.read(&mut buf).map_err(|e| BootError::io(&full, e))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            cb(out.len() as u64, total);
        }
        return Ok(out);
    }
    fs::read(&full).map_err(|e| BootError::io(&full, e))
}

#[cfg(unix)]
enum SockTarget<'a> {
    Home(String),
    Peer { peer: &'a str, full_path: String },
}

#[cfg(unix)]
fn parse_uxp_sock_target<'a>(target: &'a str, clean_rel: &str) -> Result<SockTarget<'a>, BootError> {
    if let Some(home_prefix) = target.strip_prefix("home/") {
        Ok(SockTarget::Home(format!(
            "{}/{clean_rel}",
            home_prefix.trim_matches('/')
        )))
    } else if let Some(peer_rest) = target.strip_prefix("peer/") {
        let (peer, prefix) = peer_rest
            .split_once('/')
            .unwrap_or((peer_rest, "fs/os"));
        Ok(SockTarget::Peer {
            peer,
            full_path: format!("{}/{clean_rel}", prefix.trim_matches('/')),
        })
    } else {
        Err(BootError::Cmdline(format!(
            "unsupported uxp-sock target {target:?}"
        )))
    }
}

#[cfg(unix)]
const UXP_FETCH_MAX_AGENT_LINE_BYTES: u64 = 32 * 1024 * 1024;
#[cfg(unix)]
const UXP_FETCH_CHUNK_BYTES: u64 = 1024 * 1024;
#[cfg(unix)]
const UXP_FETCH_MAX_OBJECT_BYTES: u64 = 512 * 1024 * 1024;
#[cfg(unix)]
const UXP_FETCH_PARALLEL_STREAMS: usize = 4;
/// Range requests in flight across every object this process is fetching.
///
/// Blob workers multiply with per-object streams, so without a shared limit a pull can have
/// hundreds of MiB outstanding, and on Wi-Fi nothing completes before it times out. 8 x 1 MiB
/// still covers the bandwidth-delay product of a gigabit LAN several times over.
#[cfg(unix)]
const UXP_FETCH_MAX_IN_FLIGHT: usize = 8;
/// Socket read timeout for one chunk. `uxp-agent` detects stalled peers itself (15 s without
/// data), so this only guards against a hung agent.
#[cfg(unix)]
const UXP_FETCH_SOCKET_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

#[cfg(unix)]
struct FetchSlots {
    in_use: Mutex<usize>,
    freed: std::sync::Condvar,
}

#[cfg(unix)]
static FETCH_SLOTS: FetchSlots = FetchSlots {
    in_use: Mutex::new(0),
    freed: std::sync::Condvar::new(),
};

/// One of the [`UXP_FETCH_MAX_IN_FLIGHT`] request slots, released on drop.
#[cfg(unix)]
struct FetchSlot;

#[cfg(unix)]
impl FetchSlot {
    fn acquire() -> Self {
        let mut in_use = FETCH_SLOTS.in_use.lock().unwrap_or_else(|e| e.into_inner());
        while *in_use >= UXP_FETCH_MAX_IN_FLIGHT {
            in_use = FETCH_SLOTS
                .freed
                .wait(in_use)
                .unwrap_or_else(|e| e.into_inner());
        }
        *in_use += 1;
        Self
    }
}

#[cfg(unix)]
impl Drop for FetchSlot {
    fn drop(&mut self) {
        *FETCH_SLOTS.in_use.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        FETCH_SLOTS.freed.notify_one();
    }
}

#[cfg(unix)]
fn fetch_single_uxp_chunk(
    stream: &mut std::os::unix::net::UnixStream,
    reader: &mut std::io::BufReader<std::os::unix::net::UnixStream>,
    sock_path: &Path,
    parsed_target: &SockTarget<'_>,
    clean_rel: &str,
    offset: u64,
    length: u64,
) -> Result<(Vec<u8>, Option<u64>), BootError> {
    fetch_single_uxp_chunk_with_retries(
        stream,
        reader,
        sock_path,
        parsed_target,
        clean_rel,
        offset,
        length,
        4,
    )
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn fetch_single_uxp_chunk_with_retries(
    stream: &mut std::os::unix::net::UnixStream,
    reader: &mut std::io::BufReader<std::os::unix::net::UnixStream>,
    sock_path: &Path,
    parsed_target: &SockTarget<'_>,
    clean_rel: &str,
    offset: u64,
    length: u64,
    max_attempts: u32,
) -> Result<(Vec<u8>, Option<u64>), BootError> {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    use std::io::{BufRead, Read, Write};

    let req = match parsed_target {
        SockTarget::Home(full_path) => serde_json::json!({
            "cmd": "home_read",
            "path": full_path,
            "offset": offset,
            "length": length,
        }),
        SockTarget::Peer { peer, full_path } => serde_json::json!({
            "cmd": "read",
            "peer": peer,
            "path": full_path,
            "offset": offset,
            "length": length,
        }),
    };

    let mut reply = String::new();
    let mut chunk_err = None;
    let mut chunk_reply: Option<serde_json::Value> = None;

    let max_attempts = max_attempts.max(1);
    for attempt in 0..max_attempts {
        let mut line =
            serde_json::to_string(&req).map_err(|e| BootError::Command(e.to_string()))?;
        line.push('\n');
        let io_res: Result<serde_json::Value, BootError> = (|| {
            let _slot = FetchSlot::acquire();
            stream
                .write_all(line.as_bytes())
                .map_err(|e| BootError::io(sock_path, e))?;
            stream.flush().map_err(|e| BootError::io(sock_path, e))?;

            reply.clear();
            let n = reader
                .take(UXP_FETCH_MAX_AGENT_LINE_BYTES)
                .read_line(&mut reply)
                .map_err(|e| BootError::io(sock_path, e))?;
            if n == 0 {
                return Err(BootError::Command(format!(
                    "UXP fetch {clean_rel}: uxp-agent closed socket unexpectedly at offset {offset}"
                )));
            }
            if reply.len() as u64 >= UXP_FETCH_MAX_AGENT_LINE_BYTES && !reply.ends_with('\n') {
                return Err(BootError::Command(
                    "uxp-agent response exceeded 32 MiB line limit".into(),
                ));
            }

            let parsed: serde_json::Value = serde_json::from_str(reply.trim()).map_err(|e| {
                BootError::Command(format!("invalid uxp-agent JSON reply: {e}"))
            })?;
            if parsed.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                let err = parsed
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("uxp-agent read error");
                return Err(BootError::Command(format!("UXP fetch {clean_rel}: {err}")));
            }
            Ok(parsed)
        })();

        match io_res {
            Ok(parsed) => {
                chunk_reply = Some(parsed);
                break;
            }
            Err(e) => {
                let msg = e.to_string().to_ascii_lowercase();
                let permanent = msg.contains("no such file")
                    || msg.contains("not found")
                    || msg.contains("notfound")
                    || msg.contains("enoent")
                    || msg.contains("capability denied")
                    || msg.contains("permission denied")
                    || msg.contains("offline")
                    || msg.contains("unknown peer")
                    || msg.contains("not enrolled")
                    || msg.contains("connection refused")
                    || msg.contains("no route to host")
                    || msg.contains("exceeded ");
                chunk_err = Some(e);
                if permanent || attempt + 1 >= max_attempts {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(300 * (1u64 << attempt)));
                if sock_path.exists()
                    && let Ok(fresh) = std::os::unix::net::UnixStream::connect(sock_path)
                {
                    let _ = fresh.set_read_timeout(Some(UXP_FETCH_SOCKET_TIMEOUT));
                    let _ = fresh.set_write_timeout(Some(std::time::Duration::from_secs(10)));
                    if let Ok(cloned) = fresh.try_clone() {
                        *stream = fresh;
                        *reader = std::io::BufReader::new(cloned);
                    }
                }
            }
        }
    }

    let parsed = match chunk_reply {
        Some(v) => v,
        None => return Err(chunk_err.unwrap()),
    };
    let result = parsed
        .get("result")
        .ok_or_else(|| BootError::Command("missing result in uxp-agent reply".into()))?;
    let b64 = result
        .get("data_b64")
        .or_else(|| Some(result))
        .and_then(|v| v.as_str())
        .ok_or_else(|| BootError::Command("missing data_b64 in uxp-agent reply".into()))?;
    let chunk = B64
        .decode(b64.trim())
        .map_err(|e| BootError::Command(format!("invalid base64 payload from uxp-agent: {e}")))?;
    let reported_total = result.get("total_size").and_then(|v| v.as_u64());
    Ok((chunk, reported_total))
}

#[cfg(unix)]
fn connect_uxp_socket_pair(
    sock_path: &Path,
) -> Result<
    (
        std::os::unix::net::UnixStream,
        std::io::BufReader<std::os::unix::net::UnixStream>,
    ),
    BootError,
> {
    connect_uxp_socket_pair_with_timeout(sock_path, UXP_FETCH_SOCKET_TIMEOUT)
}

#[cfg(unix)]
fn connect_uxp_socket_pair_with_timeout(
    sock_path: &Path,
    read_timeout: std::time::Duration,
) -> Result<
    (
        std::os::unix::net::UnixStream,
        std::io::BufReader<std::os::unix::net::UnixStream>,
    ),
    BootError,
> {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let stream = UnixStream::connect(sock_path).map_err(|e| BootError::io(sock_path, e))?;
    let _ = stream.set_read_timeout(Some(read_timeout));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let read_stream = stream
        .try_clone()
        .map_err(|e| BootError::io(sock_path, e))?;
    Ok((stream, std::io::BufReader::new(read_stream)))
}

#[cfg(unix)]
fn fetch_via_uxp_agent_socket_with_progress(
    spec: &str,
    clean_rel: &str,
    on_progress: Option<FetchProgressFn<'_>>,
) -> Result<Vec<u8>, BootError> {
    use std::os::unix::fs::FileTypeExt;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    let (sock_str, target) = spec
        .split_once("::")
        .ok_or_else(|| BootError::Cmdline(format!("malformed uxp-sock source {spec:?}")))?;
    let sock_path = Path::new(sock_str);
    let sock_meta = fs::symlink_metadata(sock_path).map_err(|e| BootError::io(sock_path, e))?;
    if !sock_meta.file_type().is_socket() {
        return Err(BootError::Command(format!(
            "refusing non-socket uxp-agent path {}",
            sock_path.display()
        )));
    }

    let parsed_target = parse_uxp_sock_target(target, clean_rel)?;
    let (mut stream0, mut reader0) = connect_uxp_socket_pair(sock_path)?;

    // Fetch chunk 0 first to learn `total_size` and short-circuit single-chunk objects in 1 RTT.
    let (chunk0, reported_total) = fetch_single_uxp_chunk(
        &mut stream0,
        &mut reader0,
        sock_path,
        &parsed_target,
        clean_rel,
        0,
        UXP_FETCH_CHUNK_BYTES,
    )?;

    let Some(total) = reported_total else {
        if let Some(cb) = on_progress {
            let n = chunk0.len() as u64;
            cb(n, Some(n));
        }
        return Ok(chunk0);
    };
    if total > UXP_FETCH_MAX_OBJECT_BYTES {
        return Err(BootError::Command(format!(
            "UXP fetch {clean_rel}: object size {total} exceeds 512 MiB safety cap"
        )));
    }
    let chunk0_len = chunk0.len() as u64;
    if let Some(cb) = on_progress {
        cb(chunk0_len.min(total), Some(total));
    }
    if chunk0_len >= total || chunk0.is_empty() {
        if chunk0_len != total {
            return Err(BootError::Command(format!(
                "UXP fetch {clean_rel}: truncated stream ({chunk0_len} of {total} bytes)"
            )));
        }
        return Ok(chunk0);
    }

    // Multi-chunk object (e.g. 87 MiB UKI or 141 MiB EROFS): pipeline up to 4 concurrent range
    // streams over `uxp-agent`'s pooled QUIC connection directly into disjoint output slices.
    let total_usize = usize::try_from(total)
        .map_err(|_| BootError::Command("object size overflows usize".into()))?;
    let mut out = vec![0u8; total_usize];
    let c0_usize = chunk0.len();
    out[..c0_usize].copy_from_slice(&chunk0);
    drop(chunk0);

    let step_usize = UXP_FETCH_CHUNK_BYTES as usize;
    let mut jobs: Vec<(u64, &mut [u8])> = Vec::new();
    let mut cur_off = c0_usize;
    let mut rest_slice = &mut out[c0_usize..];
    while !rest_slice.is_empty() {
        let take_len = rest_slice.len().min(step_usize);
        let (head, tail) = rest_slice.split_at_mut(take_len);
        jobs.push((cur_off as u64, head));
        cur_off += take_len;
        rest_slice = tail;
    }

    let worker_count = jobs.len().clamp(1, UXP_FETCH_PARALLEL_STREAMS);
    let next_job = AtomicUsize::new(0);
    let done_bytes = AtomicU64::new(chunk0_len);
    let abort = AtomicBool::new(false);
    let first_err: Mutex<Option<BootError>> = Mutex::new(None);
    let jobs_mutex: Vec<(u64, Mutex<Option<&mut [u8]>>)> = jobs
        .into_iter()
        .map(|(off, slice)| (off, Mutex::new(Some(slice))))
        .collect();
    let first_conn = Mutex::new(Some((stream0, reader0)));

    std::thread::scope(|s| {
        for worker_id in 0..worker_count {
            let next_ref = &next_job;
            let done_ref = &done_bytes;
            let abort_ref = &abort;
            let err_ref = &first_err;
            let jobs_ref = &jobs_mutex;
            let first_conn_ref = &first_conn;
            let target_ref = &parsed_target;

            s.spawn(move || {
                let conn_pair = if worker_id == 0 {
                    first_conn_ref
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                } else {
                    connect_uxp_socket_pair(sock_path).ok()
                };
                let Some((mut stream, mut reader)) = conn_pair else {
                    // If opening an extra parallel control connection fails, existing workers drain all jobs.
                    return;
                };

                loop {
                    if abort_ref.load(Ordering::Relaxed) {
                        break;
                    }
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= jobs_ref.len() {
                        break;
                    }
                    let (offset, ref slot_mu) = jobs_ref[idx];
                    let Some(dest_slice) = slot_mu
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                    else {
                        continue;
                    };
                    let want_len = dest_slice.len() as u64;
                    match fetch_single_uxp_chunk(
                        &mut stream,
                        &mut reader,
                        sock_path,
                        target_ref,
                        clean_rel,
                        offset,
                        want_len,
                    ) {
                        Ok((bytes, _)) if bytes.len() == dest_slice.len() => {
                            dest_slice.copy_from_slice(&bytes);
                            let now_done =
                                done_ref.fetch_add(want_len, Ordering::Relaxed) + want_len;
                            if let Some(cb) = on_progress {
                                cb(now_done.min(total), Some(total));
                            }
                        }
                        Ok((bytes, _)) => {
                            abort_ref.store(true, Ordering::Relaxed);
                            let mut g = err_ref.lock().unwrap_or_else(|e| e.into_inner());
                            if g.is_none() {
                                *g = Some(BootError::Command(format!(
                                    "UXP fetch {clean_rel}: short chunk at offset {offset} (got {}, expected {})",
                                    bytes.len(),
                                    dest_slice.len()
                                )));
                            }
                            break;
                        }
                        Err(err) => {
                            abort_ref.store(true, Ordering::Relaxed);
                            let mut g = err_ref.lock().unwrap_or_else(|e| e.into_inner());
                            if g.is_none() {
                                *g = Some(err);
                            }
                            break;
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(err);
    }
    if done_bytes.load(Ordering::Relaxed) != total {
        return Err(BootError::Command(format!(
            "UXP fetch {clean_rel}: incomplete parallel stream ({} of {total} bytes)",
            done_bytes.load(Ordering::Relaxed)
        )));
    }
    Ok(out)
}

#[cfg(all(unix, test))]
fn fetch_via_uxp_agent_stream(
    stream: &mut std::os::unix::net::UnixStream,
    sock_path: &Path,
    parsed_target: &SockTarget<'_>,
    clean_rel: &str,
) -> Result<Vec<u8>, BootError> {
    let read_stream = stream
        .try_clone()
        .map_err(|e| BootError::io(sock_path, e))?;
    let mut reader = std::io::BufReader::new(read_stream);

    let mut out = Vec::new();
    let mut offset: u64 = 0;
    let mut expected_total: Option<u64> = None;

    loop {
        let (chunk, reported_total) = fetch_single_uxp_chunk(
            stream,
            &mut reader,
            sock_path,
            parsed_target,
            clean_rel,
            offset,
            UXP_FETCH_CHUNK_BYTES,
        )?;

        let Some(total) = reported_total.or(expected_total) else {
            return Ok(chunk);
        };
        if total > UXP_FETCH_MAX_OBJECT_BYTES {
            return Err(BootError::Command(format!(
                "UXP fetch {clean_rel}: object size {total} exceeds 512 MiB safety cap"
            )));
        }
        if expected_total.is_none() {
            expected_total = Some(total);
            out.reserve(usize::try_from(total).unwrap_or(0));
        }

        if chunk.is_empty() {
            break;
        }
        offset = offset.saturating_add(chunk.len() as u64);
        if offset > UXP_FETCH_MAX_OBJECT_BYTES {
            return Err(BootError::Command(format!(
                "UXP fetch {clean_rel}: streamed bytes exceeded 512 MiB safety cap"
            )));
        }
        out.extend_from_slice(&chunk);
        if offset >= total {
            break;
        }
    }

    if let Some(total) = expected_total
        && out.len() as u64 != total
    {
        return Err(BootError::Command(format!(
            "UXP fetch {clean_rel}: truncated stream ({} of {total} bytes)",
            out.len()
        )));
    }
    Ok(out)
}

#[cfg(not(unix))]
fn fetch_via_uxp_agent_socket_with_progress(
    _spec: &str,
    _clean_rel: &str,
    _on_progress: Option<FetchProgressFn<'_>>,
) -> Result<Vec<u8>, BootError> {
    Err(BootError::Command("uxp-sock requires Unix domain sockets".into()))
}

#[cfg(target_os = "linux")]
pub mod linux_fuse {
    use super::*;
    use std::ffi::CString;
    use std::io::{IoSlice, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::FileExt;
    use std::os::unix::io::{AsRawFd, FromRawFd, RawFd};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc;

    // FUSE 7.x opcodes
    const FUSE_LOOKUP: u32 = 1;
    const FUSE_FORGET: u32 = 2;
    const FUSE_GETATTR: u32 = 3;
    const FUSE_OPEN: u32 = 14;
    const FUSE_READ: u32 = 15;
    const FUSE_STATFS: u32 = 17;
    const FUSE_RELEASE: u32 = 18;
    const FUSE_GETXATTR: u32 = 22;
    const FUSE_LISTXATTR: u32 = 23;
    const FUSE_FLUSH: u32 = 25;
    const FUSE_INIT: u32 = 26;
    const FUSE_OPENDIR: u32 = 27;
    const FUSE_READDIR: u32 = 28;
    const FUSE_RELEASEDIR: u32 = 29;
    const FUSE_ACCESS: u32 = 34;
    const FUSE_DESTROY: u32 = 38;
    const FUSE_BATCH_FORGET: u32 = 42;

    // FUSE INIT / OPEN flags & ioctls
    const FUSE_ASYNC_READ: u32 = 1 << 0;
    const FUSE_BIG_WRITES: u32 = 1 << 5;
    const FUSE_PARALLEL_DIROPS: u32 = 1 << 18;
    const FUSE_MAX_PAGES: u32 = 1 << 22;
    const FUSE_CACHE_SYMLINKS: u32 = 1 << 23;
    const FUSE_INIT_EXT: u32 = 1 << 30;
    const FUSE_PASSTHROUGH_FLAG2: u32 = 1 << 5; // bit 37 in 64-bit init flags

    // _IOW(229, 1, struct fuse_backing_map [16 bytes]) and _IOW(229, 2, uint32_t [4 bytes])
    const FUSE_DEV_IOC_BACKING_OPEN: libc::c_ulong = 0x4010_e501;
    const FUSE_DEV_IOC_BACKING_CLOSE: libc::c_ulong = 0x4004_e502;

    const ATTR_TTL_SECS: u64 = 3600;

    #[repr(C)]
    struct FuseBackingMap {
        fd: i32,
        flags: u32,
        padding: u64,
    }

    type FuseCloser = Box<dyn Fn(i32) + Send + Sync>;
    type OpenHandle = CasOpenMode<FuseCloser>;

    struct FuseJob {
        opcode: u32,
        unique: u64,
        nodeid: u64,
        body: Vec<u8>,
    }

    /// Mount `/dev/fuse` at `mount_dir` and serve verified CAS blobs until unmounted.
    pub fn serve_cas_fuse(resolver: CasResolver, mount_dir: &Path) -> Result<(), BootError> {
        raise_nofile_limit();

        let fuse_dev = Arc::new(
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/fuse")
                .map_err(|e| BootError::io("/dev/fuse", e))?,
        );

        let opts = format!(
            "fd={},rootmode=40000,user_id=0,group_id=0,allow_other,default_permissions",
            fuse_dev.as_raw_fd()
        );
        mount_fuse_fs("uxp-casd", mount_dir, "fuse.uxp-casd", &opts)?;

        let resolver = Arc::new(resolver);
        let passthrough_enabled = Arc::new(AtomicBool::new(false));
        let next_fh = Arc::new(AtomicU64::new(1));
        let handles: Arc<Mutex<HashMap<u64, Arc<OpenHandle>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let inode_backings: Arc<InodePassthroughPool<FuseCloser>> =
            Arc::new(InodePassthroughPool::with_cache_limits(
                DEFAULT_PASSTHROUGH_CACHE_MAX_ENTRIES,
                DEFAULT_PASSTHROUGH_CACHE_MAX_MEMFD_BYTES,
            ));

        let worker_count = std::thread::available_parallelism()
            .map(|n| n.get().clamp(4, 16))
            .unwrap_or(8);
        let (tx, rx) = mpsc::channel::<FuseJob>();
        let rx = Arc::new(Mutex::new(rx));
        let mut workers = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let rx = Arc::clone(&rx);
            let resolver = Arc::clone(&resolver);
            let fuse_dev = Arc::clone(&fuse_dev);
            let handles = Arc::clone(&handles);
            let inode_backings = Arc::clone(&inode_backings);
            let next_fh = Arc::clone(&next_fh);
            let passthrough_enabled = Arc::clone(&passthrough_enabled);
            workers.push(std::thread::spawn(move || {
                loop {
                    let job = {
                        let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                        guard.recv()
                    };
                    let Ok(job) = job else { break };
                    handle_fuse_job(
                        job,
                        &resolver,
                        &fuse_dev,
                        &handles,
                        &inode_backings,
                        &next_fh,
                        passthrough_enabled.load(Ordering::Acquire),
                    );
                }
            }));
        }

        let mut buf = vec![0u8; 256 * 1024];
        let mut destroy_unique: Option<u64> = None;

        let loop_res: Result<(), BootError> = loop {
            let n = match (&*fuse_dev).read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => n,
                Err(e) if e.raw_os_error() == Some(libc::EINTR) => continue,
                Err(e) if e.raw_os_error() == Some(libc::ENODEV) => break Ok(()),
                Err(e) => break Err(BootError::io("/dev/fuse", e)),
            };
            if n < 40 {
                continue;
            }

            let opcode = u32::from_ne_bytes(buf[4..8].try_into().unwrap());
            let unique = u64::from_ne_bytes(buf[8..16].try_into().unwrap());
            let nodeid = u64::from_ne_bytes(buf[16..24].try_into().unwrap());
            let body = &buf[40..n];

            match opcode {
                // FORGET messages NEVER receive a reply on /dev/fuse.
                FUSE_FORGET | FUSE_BATCH_FORGET => continue,

                FUSE_INIT => {
                    handle_fuse_init(&fuse_dev, unique, body, &passthrough_enabled);
                }

                FUSE_DESTROY => {
                    destroy_unique = Some(unique);
                    break Ok(());
                }

                _ => {
                    let _ = tx.send(FuseJob {
                        opcode,
                        unique,
                        nodeid,
                        body: body.to_vec(),
                    });
                }
            }
        };

        drop(tx);
        for worker in workers {
            let _ = worker.join();
        }
        {
            let mut guard = handles.lock().unwrap_or_else(|e| e.into_inner());
            guard.clear();
        }
        inode_backings.clear_cache();
        if let Some(unique) = destroy_unique {
            write_reply(&fuse_dev, unique, &[]);
        }
        loop_res
    }

    fn handle_fuse_init(
        fuse_dev: &File,
        unique: u64,
        body: &[u8],
        passthrough_enabled: &AtomicBool,
    ) {
        if body.len() < 16 {
            write_error(fuse_dev, unique, libc::EINVAL);
            return;
        }
        let in_minor = u32::from_ne_bytes(body[4..8].try_into().unwrap());
        let in_flags = u32::from_ne_bytes(body[12..16].try_into().unwrap());
        let in_flags2 = if (in_flags & FUSE_INIT_EXT) != 0 && body.len() >= 20 {
            u32::from_ne_bytes(body[16..20].try_into().unwrap())
        } else {
            0
        };

        let mut out_flags = in_flags
            & (FUSE_ASYNC_READ
                | FUSE_BIG_WRITES
                | FUSE_PARALLEL_DIROPS
                | FUSE_MAX_PAGES
                | FUSE_CACHE_SYMLINKS
                | FUSE_INIT_EXT);
        let mut out_flags2 = 0u32;
        let mut max_stack_depth = 0u32;

        if (in_flags & FUSE_INIT_EXT) != 0 && (in_flags2 & FUSE_PASSTHROUGH_FLAG2) != 0 {
            out_flags |= FUSE_INIT_EXT;
            out_flags2 |= FUSE_PASSTHROUGH_FLAG2;
            max_stack_depth = 1;
            passthrough_enabled.store(true, Ordering::Release);
            tracing::info!(
                minor = in_minor,
                cache_max_entries = DEFAULT_PASSTHROUGH_CACHE_MAX_ENTRIES,
                "negotiated zero-copy on-disk FUSE_PASSTHROUGH (max_stack_depth=1)"
            );
        } else {
            tracing::warn!(
                minor = in_minor,
                in_flags = format_args!("{in_flags:#x}"),
                in_flags2 = format_args!("{in_flags2:#x}"),
                "kernel did not advertise FUSE_PASSTHROUGH; falling back to userspace FUSE_READ"
            );
        }

        // fuse_init_out is 64 bytes (total packet 80 bytes with 16-byte header)
        let mut out = [0u8; 64];
        out[0..4].copy_from_slice(&7u32.to_ne_bytes()); // major = 7
        out[4..8].copy_from_slice(&in_minor.min(40).to_ne_bytes());
        out[8..12].copy_from_slice(&(1024u32 * 1024).to_ne_bytes()); // max_readahead 1 MiB
        out[12..16].copy_from_slice(&out_flags.to_ne_bytes());
        out[16..18].copy_from_slice(&128u16.to_ne_bytes()); // max_background
        out[18..20].copy_from_slice(&96u16.to_ne_bytes()); // congestion_threshold
        out[20..24].copy_from_slice(&(128u32 * 1024).to_ne_bytes()); // max_write
        out[24..28].copy_from_slice(&1u32.to_ne_bytes()); // time_gran
        out[28..30].copy_from_slice(&256u16.to_ne_bytes()); // max_pages (1 MiB)
        out[32..36].copy_from_slice(&out_flags2.to_ne_bytes());
        out[36..40].copy_from_slice(&max_stack_depth.to_ne_bytes());
        write_reply(fuse_dev, unique, &out);
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_fuse_job(
        job: FuseJob,
        resolver: &CasResolver,
        fuse_dev: &Arc<File>,
        handles: &Mutex<HashMap<u64, Arc<OpenHandle>>>,
        inode_backings: &InodePassthroughPool<FuseCloser>,
        next_fh: &AtomicU64,
        passthrough_enabled: bool,
    ) {
        let FuseJob {
            opcode,
            unique,
            nodeid,
            body,
        } = job;
        match opcode {
            FUSE_LOOKUP => {
                let name_bytes = body.split(|&b| b == 0).next().unwrap_or(&[]);
                let Ok(name) = std::str::from_utf8(name_bytes) else {
                    write_error(fuse_dev, unique, libc::ENOENT);
                    return;
                };

                if nodeid == ROOT_INO {
                    if let Some(shard) = CasResolver::parse_shard_name(name) {
                        let ino = CasResolver::shard_to_ino(shard);
                        let entry = encode_entry_out(ino, libc::S_IFDIR | 0o555, 2, 0);
                        write_reply(fuse_dev, unique, &entry);
                    } else {
                        write_error(fuse_dev, unique, libc::ENOENT);
                    }
                } else if let Some(shard) = CasResolver::ino_to_shard(nodeid) {
                    match resolver.lookup_blob_metadata(shard, name) {
                        Ok(Some(blob)) => {
                            let entry =
                                encode_entry_out(blob.ino, libc::S_IFREG | 0o444, 1, blob.size);
                            write_reply(fuse_dev, unique, &entry);
                        }
                        Ok(None) => write_error(fuse_dev, unique, libc::ENOENT),
                        Err(BootError::IntegrityMismatch { cid }) => {
                            tracing::error!(
                                cid = %cid,
                                "CAS integrity mismatch; failing closed with EIO"
                            );
                            write_error(fuse_dev, unique, libc::EIO);
                        }
                        Err(e) => {
                            tracing::warn!("CAS lookup error: {e}");
                            write_error(fuse_dev, unique, libc::EIO);
                        }
                    }
                } else {
                    write_error(fuse_dev, unique, libc::ENOENT);
                }
            }

            FUSE_GETATTR => {
                if nodeid == ROOT_INO {
                    let attr = encode_attr_out(ROOT_INO, libc::S_IFDIR | 0o555, 258, 0);
                    write_reply(fuse_dev, unique, &attr);
                } else if CasResolver::ino_to_shard(nodeid).is_some() {
                    let attr = encode_attr_out(nodeid, libc::S_IFDIR | 0o555, 2, 0);
                    write_reply(fuse_dev, unique, &attr);
                } else if let Some(blob) = resolver.get_by_ino(nodeid) {
                    let attr = encode_attr_out(blob.ino, libc::S_IFREG | 0o444, 1, blob.size);
                    write_reply(fuse_dev, unique, &attr);
                } else {
                    write_error(fuse_dev, unique, libc::ENOENT);
                }
            }

            // OverlayFS checks xattrs on lower layers; GETXATTR must return ENODATA (not ENOSYS),
            // while LISTXATTR must succeed with an empty attribute list (size = 0).
            FUSE_GETXATTR => {
                write_error(fuse_dev, unique, libc::ENODATA);
            }

            FUSE_LISTXATTR => {
                write_reply(fuse_dev, unique, encode_empty_listxattr_reply(&body));
            }

            FUSE_ACCESS => {
                if body.len() >= 4 {
                    let mask = u32::from_ne_bytes(body[0..4].try_into().unwrap()) as i32;
                    if (mask & libc::W_OK) != 0 {
                        write_error(fuse_dev, unique, libc::EROFS);
                    } else {
                        write_reply(fuse_dev, unique, &[]);
                    }
                } else {
                    write_reply(fuse_dev, unique, &[]);
                }
            }

            FUSE_OPEN => {
                if body.len() < 4 {
                    write_error(fuse_dev, unique, libc::EINVAL);
                    return;
                }
                let flags = u32::from_ne_bytes(body[0..4].try_into().unwrap()) as i32;
                if (flags & (libc::O_WRONLY | libc::O_RDWR)) != 0 {
                    write_error(fuse_dev, unique, libc::EROFS);
                    return;
                }
                let Some(blob) = resolver.get_by_ino(nodeid) else {
                    write_error(fuse_dev, unique, libc::ENOENT);
                    return;
                };

                let fh = next_fh.fetch_add(1, Ordering::Relaxed);
                let open_res = if passthrough_enabled {
                    let close_dev = Arc::clone(fuse_dev);
                    inode_backings
                        .acquire_or_open_with_memfd_fallback(
                            nodeid,
                            || resolver.open_verified_disk_blob(&blob),
                            || {
                                if blob.size <= MAX_SEALED_MEMFD_BYTES {
                                    match create_sealed_memfd(&blob) {
                                        Ok(mem_file) => Ok(Some((mem_file, blob.size))),
                                        Err(BootError::Io { path, source })
                                            if path == Path::new("memfd_create")
                                                && source.raw_os_error() == Some(libc::ENOSYS) =>
                                        {
                                            Ok(None)
                                        }
                                        Err(err) => Err(err),
                                    }
                                } else {
                                    Ok(None)
                                }
                            },
                            |f| try_register_passthrough(fuse_dev.as_raw_fd(), f.as_raw_fd()),
                            move || {
                                Box::new(move |bid| {
                                    close_passthrough(close_dev.as_raw_fd(), bid);
                                })
                            },
                            |mode| {
                                handles
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(fh, Arc::new(mode));
                            },
                        )
                        .map(|(flags, bid, _used_memfd)| (flags, bid))
                } else {
                    resolver.open_verified_disk_blob(&blob).map(|backing_file| {
                        let mode = CasOpenMode::Direct(backing_file);
                        let flags = mode.open_flags();
                        handles
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(fh, Arc::new(mode));
                        (flags, 0)
                    })
                };

                let (open_flags, backing_id_out) = match open_res {
                    Ok(pair) => pair,
                    Err(BootError::IntegrityMismatch { cid }) => {
                        tracing::error!(
                            cid = %cid,
                            "CAS integrity mismatch on open; failing closed with EIO"
                        );
                        write_error(fuse_dev, unique, libc::EIO);
                        return;
                    }
                    Err(e) => {
                        tracing::warn!(
                            cid = %blob.cid_hex,
                            error = %e,
                            "CAS backing open failed; failing closed with EIO"
                        );
                        write_error(fuse_dev, unique, libc::EIO);
                        return;
                    }
                };

                let mut out = [0u8; 16];
                out[0..8].copy_from_slice(&fh.to_ne_bytes());
                out[8..12].copy_from_slice(&open_flags.to_ne_bytes());
                out[12..16].copy_from_slice(&backing_id_out.to_ne_bytes());
                write_reply(fuse_dev, unique, &out);
            }

            FUSE_READ => {
                if body.len() < 20 {
                    write_error(fuse_dev, unique, libc::EINVAL);
                    return;
                }
                let fh = u64::from_ne_bytes(body[0..8].try_into().unwrap());
                let offset = u64::from_ne_bytes(body[8..16].try_into().unwrap());
                let size = u32::from_ne_bytes(body[16..20].try_into().unwrap()) as usize;

                let handle = {
                    let guard = handles.lock().unwrap_or_else(|e| e.into_inner());
                    guard.get(&fh).cloned()
                };
                let Some(handle) = handle else {
                    write_error(fuse_dev, unique, libc::EBADF);
                    return;
                };

                let cap = size.min(1024 * 1024);
                let mut data = vec![0u8; cap];
                let read_res = if let Some(direct) = handle.direct_file() {
                    read_full_at(direct, &mut data, offset)
                } else if let Some(blob) = resolver.get_by_ino(nodeid) {
                    File::open(&blob.path).and_then(|f| read_full_at(&f, &mut data, offset))
                } else {
                    Err(std::io::Error::from_raw_os_error(libc::ENOENT))
                };
                match read_res {
                    Ok(read_n) => {
                        write_reply(fuse_dev, unique, &data[..read_n]);
                    }
                    Err(_) => write_error(fuse_dev, unique, libc::EIO),
                }
            }

            FUSE_FLUSH => {
                write_reply(fuse_dev, unique, &[]);
            }

            FUSE_RELEASE => {
                if body.len() >= 8 {
                    let fh = u64::from_ne_bytes(body[0..8].try_into().unwrap());
                    let _removed = handles
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&fh);
                }
                write_reply(fuse_dev, unique, &[]);
            }

            FUSE_OPENDIR => {
                if nodeid == ROOT_INO || CasResolver::ino_to_shard(nodeid).is_some() {
                    let out = [0u8; 16];
                    write_reply(fuse_dev, unique, &out);
                } else {
                    write_error(fuse_dev, unique, libc::ENOTDIR);
                }
            }

            FUSE_READDIR => {
                if body.len() < 20 {
                    write_error(fuse_dev, unique, libc::EINVAL);
                    return;
                }
                let offset = u64::from_ne_bytes(body[8..16].try_into().unwrap()) as usize;
                let max_size = u32::from_ne_bytes(body[16..20].try_into().unwrap()) as usize;

                let entries = build_readdir_entries(resolver, nodeid);
                let mut out = Vec::new();
                for (idx, (ino, typ, name)) in entries.iter().enumerate().skip(offset) {
                    let rec = encode_dirent(*ino, (idx + 1) as u64, *typ, name.as_bytes());
                    if out.len() + rec.len() > max_size {
                        break;
                    }
                    out.extend_from_slice(&rec);
                }
                write_reply(fuse_dev, unique, &out);
            }

            FUSE_RELEASEDIR => {
                write_reply(fuse_dev, unique, &[]);
            }

            FUSE_STATFS => {
                let mut out = [0u8; 80];
                out[40..44].copy_from_slice(&4096u32.to_ne_bytes()); // bsize
                out[44..48].copy_from_slice(&255u32.to_ne_bytes()); // namelen
                out[48..52].copy_from_slice(&4096u32.to_ne_bytes()); // frsize
                write_reply(fuse_dev, unique, &out);
            }

            _ => {
                write_error(fuse_dev, unique, libc::ENOSYS);
            }
        }
    }

    /// Copy warm blobs `<= 16 MiB` into a write/resize-sealed Linux `memfd` and verify BLAKE3
    /// while copying so CAS bytes can never be mutated behind a `FUSE_PASSTHROUGH` FD.
    pub(super) fn create_sealed_memfd(blob: &VerifiedBlobEntry) -> Result<File, BootError> {
        let cname = CString::new("uxp-cas-blob").unwrap();
        let fd = unsafe {
            libc::memfd_create(
                cname.as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return Err(BootError::io("memfd_create", std::io::Error::last_os_error()));
        }
        let mut mem_file = unsafe { File::from_raw_fd(fd) };
        let mut disk_file = File::open(&blob.path).map_err(|e| BootError::io(&blob.path, e))?;

        let mut hasher = blake3::Hasher::new();
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = disk_file
                .read(&mut buf)
                .map_err(|e| BootError::io(&blob.path, e))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_SEALED_MEMFD_BYTES {
                return Err(BootError::IntegrityMismatch {
                    cid: blob.cid_hex.clone(),
                });
            }
            hasher.update(&buf[..n]);
            mem_file
                .write_all(&buf[..n])
                .map_err(|e| BootError::io("memfd", e))?;
        }
        if hasher.finalize().as_bytes() != &blob.cid {
            return Err(BootError::IntegrityMismatch {
                cid: blob.cid_hex.clone(),
            });
        }

        let seals =
            libc::F_SEAL_SEAL | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE;
        let rc = unsafe { libc::fcntl(mem_file.as_raw_fd(), libc::F_ADD_SEALS, seals) };
        if rc < 0 {
            return Err(BootError::io("fcntl(F_ADD_SEALS)", std::io::Error::last_os_error()));
        }
        mem_file
            .seek(SeekFrom::Start(0))
            .map_err(|e| BootError::io("memfd", e))?;
        Ok(mem_file)
    }

    fn try_register_passthrough(fuse_fd: RawFd, backing_fd: RawFd) -> Option<i32> {
        static LOGGED_FAILURE: AtomicBool = AtomicBool::new(false);
        let map = FuseBackingMap {
            fd: backing_fd,
            flags: 0,
            padding: 0,
        };
        let rc = unsafe { libc::ioctl(fuse_fd, FUSE_DEV_IOC_BACKING_OPEN as _, &map) };
        if rc > 0 {
            Some(rc)
        } else {
            let err = std::io::Error::last_os_error();
            if !LOGGED_FAILURE.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    error = %err,
                    "FUSE_DEV_IOC_BACKING_OPEN failed; falling back from direct disk passthrough"
                );
            }
            None
        }
    }

    fn close_passthrough(fuse_fd: RawFd, backing_id: i32) {
        let id = backing_id as u32;
        unsafe {
            let _ = libc::ioctl(fuse_fd, FUSE_DEV_IOC_BACKING_CLOSE as _, &id);
        }
    }

    fn read_full_at(file: &File, buf: &mut [u8], mut offset: u64) -> std::io::Result<usize> {
        let mut total = 0usize;
        while total < buf.len() {
            match file.read_at(&mut buf[total..], offset) {
                Ok(0) => break,
                Ok(n) => {
                    total += n;
                    offset += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(total)
    }

    fn encode_dirent(ino: u64, off: u64, typ: u32, name: &[u8]) -> Vec<u8> {
        let raw_len = 24 + name.len();
        let padded = (raw_len + 7) & !7;
        let mut buf = vec![0u8; padded];
        buf[0..8].copy_from_slice(&ino.to_ne_bytes());
        buf[8..16].copy_from_slice(&off.to_ne_bytes());
        buf[16..20].copy_from_slice(&(name.len() as u32).to_ne_bytes());
        buf[20..24].copy_from_slice(&typ.to_ne_bytes());
        buf[24..24 + name.len()].copy_from_slice(name);
        buf
    }

    fn encode_fuse_attr(ino: u64, mode: u32, nlink: u32, size: u64) -> [u8; 88] {
        let mut attr = [0u8; 88];
        let blocks = size.div_ceil(512);
        attr[0..8].copy_from_slice(&ino.to_ne_bytes());
        attr[8..16].copy_from_slice(&size.to_ne_bytes());
        attr[16..24].copy_from_slice(&blocks.to_ne_bytes());
        attr[24..32].copy_from_slice(&1u64.to_ne_bytes()); // atime = 1
        attr[32..40].copy_from_slice(&1u64.to_ne_bytes()); // mtime = 1
        attr[40..48].copy_from_slice(&1u64.to_ne_bytes()); // ctime = 1
        attr[60..64].copy_from_slice(&mode.to_ne_bytes());
        attr[64..68].copy_from_slice(&nlink.to_ne_bytes());
        attr[80..84].copy_from_slice(&4096u32.to_ne_bytes()); // blksize
        attr
    }

    fn encode_entry_out(ino: u64, mode: u32, nlink: u32, size: u64) -> [u8; 128] {
        let mut out = [0u8; 128];
        out[0..8].copy_from_slice(&ino.to_ne_bytes()); // nodeid
        out[8..16].copy_from_slice(&1u64.to_ne_bytes()); // generation
        out[16..24].copy_from_slice(&ATTR_TTL_SECS.to_ne_bytes()); // entry_valid
        out[24..32].copy_from_slice(&ATTR_TTL_SECS.to_ne_bytes()); // attr_valid
        out[40..128].copy_from_slice(&encode_fuse_attr(ino, mode, nlink, size));
        out
    }

    fn encode_attr_out(ino: u64, mode: u32, nlink: u32, size: u64) -> [u8; 104] {
        let mut out = [0u8; 104];
        out[0..8].copy_from_slice(&ATTR_TTL_SECS.to_ne_bytes()); // attr_valid
        out[16..104].copy_from_slice(&encode_fuse_attr(ino, mode, nlink, size));
        out
    }

    fn write_reply(mut fuse_dev: &File, unique: u64, payload: &[u8]) {
        let total_len = (16 + payload.len()) as u32;
        let mut hdr = [0u8; 16];
        hdr[0..4].copy_from_slice(&total_len.to_ne_bytes());
        hdr[4..8].copy_from_slice(&0i32.to_ne_bytes());
        hdr[8..16].copy_from_slice(&unique.to_ne_bytes());
        let slices = [IoSlice::new(&hdr), IoSlice::new(payload)];
        let _ = fuse_dev.write_vectored(&slices);
    }

    fn write_error(mut fuse_dev: &File, unique: u64, errno: i32) {
        let mut hdr = [0u8; 16];
        hdr[0..4].copy_from_slice(&16u32.to_ne_bytes());
        hdr[4..8].copy_from_slice(&(-errno.abs()).to_ne_bytes());
        hdr[8..16].copy_from_slice(&unique.to_ne_bytes());
        let _ = fuse_dev.write_all(&hdr);
    }

    fn raise_nofile_limit() {
        unsafe {
            let mut rlim = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut rlim) == 0 && rlim.rlim_cur < rlim.rlim_max
            {
                rlim.rlim_cur = rlim.rlim_max;
                let _ = libc::setrlimit(libc::RLIMIT_NOFILE, &rlim);
            }
        }
    }

    fn mount_fuse_fs(
        source: &str,
        target: &Path,
        fstype: &str,
        opts: &str,
    ) -> Result<(), BootError> {
        let c_src = CString::new(source).map_err(|e| BootError::Command(e.to_string()))?;
        let c_tgt = CString::new(target.as_os_str().as_bytes())
            .map_err(|e| BootError::Command(e.to_string()))?;
        let c_fs = CString::new(fstype).map_err(|e| BootError::Command(e.to_string()))?;
        let c_opts = CString::new(opts).map_err(|e| BootError::Command(e.to_string()))?;
        let rc = unsafe {
            libc::mount(
                c_src.as_ptr(),
                c_tgt.as_ptr(),
                c_fs.as_ptr(),
                libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
                c_opts.as_ptr().cast(),
            )
        };
        if rc != 0 {
            return Err(BootError::io(target, std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn resolver_verifies_valid_blobs_rejects_corruption_and_hydrates_from_upstream() {
        let tmp = TempDir::new().unwrap();
        let local_store = CasStore::new(tmp.path().join("local/blobs"));
        let upstream_repo = tmp.path().join("upstream");
        let upstream_store = CasStore::new(upstream_repo.join("blobs"));

        // Local valid blob
        let payload_a = b"verified local nix store binary";
        let cid_a = local_store.write_verified_blob(payload_a).unwrap();
        let hex_a = encode_hex(&cid_a);

        // Cold blob only present on upstream
        let payload_b = b"cold blob hydrated lazily from upstream repo";
        let cid_b = upstream_store.write_verified_blob(payload_b).unwrap();
        let hex_b = encode_hex(&cid_b);

        let resolver =
            CasResolver::new(local_store.clone(), vec![upstream_repo.to_string_lossy().into()]);

        // 1. Warm lookup verifies and assigns stable inode
        let resolved_a = resolver
            .lookup_blob(cid_a[0], &hex_a)
            .unwrap()
            .expect("should resolve local blob");
        assert_eq!(resolved_a.size, payload_a.len() as u64);
        assert!(resolved_a.ino >= FIRST_BLOB_INO);

        // 2. Cold lookup hydrates from upstream, verifies BLAKE3, and promotes to local store
        let resolved_b = resolver
            .lookup_blob(cid_b[0], &hex_b)
            .unwrap()
            .expect("should lazily hydrate upstream blob");
        assert_eq!(resolved_b.size, payload_b.len() as u64);
        assert!(local_store.blob_path(&hex_b).exists());

        // 3. Corrupting the blob on disk (changing size/content) triggers fail-closed IntegrityMismatch
        fs::write(local_store.blob_path(&hex_a), b"TAMPERED BYTES!!").unwrap();
        let err = resolver.lookup_blob(cid_a[0], &hex_a).unwrap_err();
        assert!(matches!(err, BootError::IntegrityMismatch { .. }));
    }

    #[test]
    fn open_verified_backing_file_rejects_post_lookup_corruption_for_small_and_large_blobs() {
        let tmp = TempDir::new().unwrap();
        let store = CasStore::new(tmp.path().join("blobs"));
        let resolver = CasResolver::new(store.clone(), Vec::new());

        // 1. Small blob (<= 16 MiB)
        let small_payload = vec![0x42u8; 4096];
        let small_cid = store.write_verified_blob(&small_payload).unwrap();
        let small_hex = encode_hex(&small_cid);
        let small_entry = resolver
            .lookup_blob(small_cid[0], &small_hex)
            .unwrap()
            .expect("small blob should resolve");

        // 2. Large blob (> 16 MiB)
        let mut large_payload = vec![0x55u8; (MAX_SEALED_MEMFD_BYTES as usize) + 128];
        large_payload[0] = 0xAA;
        let large_cid = store.write_verified_blob(&large_payload).unwrap();
        let large_hex = encode_hex(&large_cid);
        let large_entry = resolver
            .lookup_blob(large_cid[0], &large_hex)
            .unwrap()
            .expect("large blob should resolve");

        // Uncorrupted opens succeed and verify cleanly
        {
            let mut f = open_verified_backing_file(&small_entry, true).unwrap();
            let mut got = Vec::new();
            f.read_to_end(&mut got).unwrap();
            assert_eq!(got, small_payload);
        }
        {
            let mut f = open_verified_backing_file(&large_entry, true).unwrap();
            let mut got = Vec::new();
            f.read_to_end(&mut got).unwrap();
            assert_eq!(got.len(), large_payload.len());
            assert_eq!(got[0], 0xAA);
        }

        // Flip 1 byte on disk (preserving exact file size) AFTER lookup_blob cached the entry!
        let mut corrupt_small = small_payload;
        corrupt_small[123] ^= 0xff;
        fs::write(&small_entry.path, &corrupt_small).unwrap();

        let mut corrupt_large = large_payload;
        corrupt_large[MAX_SEALED_MEMFD_BYTES as usize + 10] ^= 0xff;
        fs::write(&large_entry.path, &corrupt_large).unwrap();

        assert!(matches!(
            open_verified_backing_file(&small_entry, true),
            Err(BootError::IntegrityMismatch { .. })
        ));
        assert!(matches!(
            open_verified_backing_file(&small_entry, false),
            Err(BootError::IntegrityMismatch { .. })
        ));
        assert!(matches!(
            open_verified_backing_file(&large_entry, true),
            Err(BootError::IntegrityMismatch { .. })
        ));

        // Direct verify_file_digest_matches check
        let mut f = File::open(&small_entry.path).unwrap();
        assert!(matches!(
            verify_file_digest_matches(&mut f, &small_entry.path, &small_entry.cid, &small_entry.cid_hex),
            Err(BootError::IntegrityMismatch { .. })
        ));
    }

    #[test]
    fn readdir_and_lookup_assign_identical_inodes() {
        let tmp = TempDir::new().unwrap();
        let store = CasStore::new(tmp.path().join("blobs"));

        // Find two payloads landing in the same 0x00..=0xff shard
        let mut seen: HashMap<u8, (Vec<u8>, [u8; 32])> = HashMap::new();
        let mut pair = None;
        for i in 0u64..10_000 {
            let payload = format!("shard-collision-probe-{i}").into_bytes();
            let cid = *blake3::hash(&payload).as_bytes();
            if let Some((prev_payload, prev_cid)) = seen.get(&cid[0]) {
                pair = Some(((prev_payload.clone(), *prev_cid), (payload, cid)));
                break;
            }
            seen.insert(cid[0], (payload, cid));
        }
        let ((p1, cid1), (p2, cid2)) = pair.expect("should find two blobs sharing a shard");
        assert_eq!(cid1[0], cid2[0]);
        let shard = cid1[0];
        let shard_ino = CasResolver::shard_to_ino(shard);

        store.write_verified_blob(&p1).unwrap();
        store.write_verified_blob(&p2).unwrap();
        let hex1 = encode_hex(&cid1);
        let hex2 = encode_hex(&cid2);

        // Order A: FUSE_READDIR first, then FUSE_LOOKUP
        let resolver_a = CasResolver::new(store.clone(), Vec::new());
        let entries_a = build_readdir_entries(&resolver_a, shard_ino);
        let d_ino1 = entries_a
            .iter()
            .find(|(_, _, n)| n == &hex1)
            .map(|(ino, _, _)| *ino)
            .expect("hex1 in readdir");
        let d_ino2 = entries_a
            .iter()
            .find(|(_, _, n)| n == &hex2)
            .map(|(ino, _, _)| *ino)
            .expect("hex2 in readdir");
        let st_ino1 = resolver_a.lookup_blob(shard, &hex1).unwrap().unwrap().ino;
        let st_ino2 = resolver_a.lookup_blob(shard, &hex2).unwrap().unwrap().ino;
        assert_eq!(d_ino1, st_ino1);
        assert_eq!(d_ino2, st_ino2);
        assert_ne!(d_ino1, d_ino2);

        // Order B: FUSE_LOOKUP on one blob first, then FUSE_READDIR, then FUSE_LOOKUP on second
        let resolver_b = CasResolver::new(store, Vec::new());
        let st_b1 = resolver_b.lookup_blob(shard, &hex1).unwrap().unwrap().ino;
        let entries_b = build_readdir_entries(&resolver_b, shard_ino);
        let d_b1 = entries_b
            .iter()
            .find(|(_, _, n)| n == &hex1)
            .map(|(ino, _, _)| *ino)
            .unwrap();
        let d_b2 = entries_b
            .iter()
            .find(|(_, _, n)| n == &hex2)
            .map(|(ino, _, _)| *ino)
            .unwrap();
        let st_b2 = resolver_b.lookup_blob(shard, &hex2).unwrap().unwrap().ino;
        assert_eq!(d_b1, st_b1);
        assert_eq!(d_b2, st_b2);
    }

    #[test]
    fn fetch_upstream_object_rejects_insecure_http_by_default() {
        let err = fetch_upstream_object_with_options(
            "http://127.0.0.1:9/repo",
            "blobs/00/deadbeef",
            false,
        )
        .unwrap_err();
        assert!(matches!(err, BootError::Cmdline(_)));

        let err_upper = fetch_upstream_object_with_options(
            "HTTP://example.com/repo",
            "blobs/00/deadbeef",
            false,
        )
        .unwrap_err();
        assert!(matches!(err_upper, BootError::Cmdline(_)));
    }

    #[test]
    fn listxattr_returns_zero_size_instead_of_error_and_passthrough_omits_keep_cache() {
        // Size query (req_size == 0) returns 8-byte fuse_getxattr_out { size: 0, padding: 0 }.
        assert_eq!(encode_empty_listxattr_reply(&0u32.to_ne_bytes()), &[0u8; 8]);
        assert_eq!(encode_empty_listxattr_reply(&[]), &[0u8; 8]);
        // Buffer fill (req_size > 0) returns 0 bytes.
        assert_eq!(encode_empty_listxattr_reply(&256u32.to_ne_bytes()), &[] as &[u8]);

        // Linux `fuse_file_passthrough_open` (`fs/fuse/iomode.c`) rejects any bits outside
        // `FOPEN_PASSTHROUGH | FOPEN_DIRECT_IO | FOPEN_PARALLEL_DIRECT_WRITES | FOPEN_NOFLUSH` (0xe1).
        const KERNEL_ALLOWED_PASSTHROUGH_MASK: u32 = 0xe1;
        assert_eq!(FOPEN_PASSTHROUGH & !KERNEL_ALLOWED_PASSTHROUGH_MASK, 0);
        assert_ne!(
            (FOPEN_PASSTHROUGH | FOPEN_KEEP_CACHE) & !KERNEL_ALLOWED_PASSTHROUGH_MASK,
            0
        );
    }

    #[test]
    fn passthrough_pool_shares_single_backing_id_across_concurrent_opens_and_closes_on_last_release()
    {
        use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

        let tmp = TempDir::new().unwrap();
        let blob_path = tmp.path().join("blob.bin");
        fs::write(&blob_path, b"shared binary payload").unwrap();

        type Closer = Box<dyn Fn(i32) + Send + Sync>;
        let pool: Arc<InodePassthroughPool<Closer>> = Arc::new(InodePassthroughPool::new());
        let handles: Arc<Mutex<HashMap<u64, Arc<CasOpenMode<Closer>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let opens_count = Arc::new(AtomicUsize::new(0));
        let next_bid = Arc::new(AtomicI32::new(100));
        let closed_bids: Arc<Mutex<Vec<i32>>> = Arc::new(Mutex::new(Vec::new()));

        // Spawn 8 concurrent openers against the same FUSE inode (nodeid = 300).
        let mut threads = Vec::new();
        for fh in 1u64..=8 {
            let pool = Arc::clone(&pool);
            let handles = Arc::clone(&handles);
            let opens_count = Arc::clone(&opens_count);
            let next_bid = Arc::clone(&next_bid);
            let closed_bids = Arc::clone(&closed_bids);
            let blob_path = blob_path.clone();
            threads.push(std::thread::spawn(move || {
                pool.acquire_or_open(
                    300,
                    || {
                        opens_count.fetch_add(1, Ordering::SeqCst);
                        File::open(&blob_path).map_err(|e| BootError::io(&blob_path, e))
                    },
                    |_| Some(next_bid.fetch_add(1, Ordering::SeqCst)),
                    || {
                        let closed = Arc::clone(&closed_bids);
                        Box::new(move |bid| {
                            closed.lock().unwrap().push(bid);
                        })
                    },
                    |mode| {
                        handles.lock().unwrap().insert(fh, Arc::new(mode));
                    },
                )
                .unwrap()
            }));
        }

        let results: Vec<(u32, i32)> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        for &(flags, bid) in &results {
            assert_eq!(flags, FOPEN_PASSTHROUGH);
            assert_eq!(flags & FOPEN_KEEP_CACHE, 0);
            assert_eq!(bid, 100);
        }
        // Only ONE disk open + passthrough registration occurred across all 8 concurrent handles!
        assert_eq!(opens_count.load(Ordering::SeqCst), 1);
        assert!(closed_bids.lock().unwrap().is_empty());

        // Releasing 7 of the 8 handles keeps backing_id 100 alive.
        for fh in 1u64..=7 {
            handles.lock().unwrap().remove(&fh);
        }
        assert!(closed_bids.lock().unwrap().is_empty());

        // Releasing the final handle closes backing_id 100 exactly once.
        handles.lock().unwrap().remove(&8);
        assert_eq!(*closed_bids.lock().unwrap(), vec![100]);

        // A subsequent open after all handles closed registers a fresh backing_id (101).
        let (flags2, bid2) = pool
            .acquire_or_open(
                300,
                || {
                    opens_count.fetch_add(1, Ordering::SeqCst);
                    File::open(&blob_path).map_err(|e| BootError::io(&blob_path, e))
                },
                |_| Some(next_bid.fetch_add(1, Ordering::SeqCst)),
                || {
                    let closed = Arc::clone(&closed_bids);
                    Box::new(move |bid| {
                        closed.lock().unwrap().push(bid);
                    })
                },
                |mode| {
                    handles.lock().unwrap().insert(9, Arc::new(mode));
                },
            )
            .unwrap();
        assert_eq!(flags2, FOPEN_PASSTHROUGH);
        assert_eq!(bid2, 101);
        assert_eq!(opens_count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn passthrough_pool_lru_cache_reuses_backing_across_releases_and_evicts_by_budget() {
        use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

        let tmp = TempDir::new().unwrap();
        let blob_path = tmp.path().join("cached.bin");
        fs::write(&blob_path, b"warm cached payload").unwrap();

        type Closer = Box<dyn Fn(i32) + Send + Sync>;
        let pool: InodePassthroughPool<Closer> = InodePassthroughPool::with_cache_limits(2, 1024);
        let handles: Mutex<HashMap<u64, Arc<CasOpenMode<Closer>>>> = Mutex::new(HashMap::new());
        let opens = AtomicUsize::new(0);
        let next_bid = AtomicI32::new(10);
        let closed_bids: Arc<Mutex<Vec<i32>>> = Arc::new(Mutex::new(Vec::new()));

        let open_node = |fh: u64, nodeid: u64, memfd_bytes: u64| {
            pool.acquire_or_open_with_budget(
                nodeid,
                memfd_bytes,
                || {
                    opens.fetch_add(1, Ordering::SeqCst);
                    File::open(&blob_path).map_err(|e| BootError::io(&blob_path, e))
                },
                |_| Some(next_bid.fetch_add(1, Ordering::SeqCst)),
                || {
                    let closed = Arc::clone(&closed_bids);
                    Box::new(move |bid| {
                        closed.lock().unwrap().push(bid);
                    })
                },
                |mode| {
                    handles.lock().unwrap().insert(fh, Arc::new(mode));
                },
            )
            .unwrap()
        };

        // 1. Open node 400 (512 B), then release it: cache keeps backing_id 10 warm!
        let (_, bid1) = open_node(1, 400, 512);
        assert_eq!(bid1, 10);
        handles.lock().unwrap().remove(&1);
        assert!(closed_bids.lock().unwrap().is_empty());

        // 2. Re-open node 400 after release: instant LRU hit, ZERO extra open_file calls!
        let (_, bid1_again) = open_node(2, 400, 512);
        assert_eq!(bid1_again, 10);
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        handles.lock().unwrap().remove(&2);

        // 3. Open node 401 (512 B) -> total memfd = 1024 B (within budget, both 400 & 401 cached).
        let (_, bid2) = open_node(3, 401, 512);
        assert_eq!(bid2, 11);
        handles.lock().unwrap().remove(&3);
        assert!(closed_bids.lock().unwrap().is_empty());

        // 4. Touch node 400 so 401 becomes LRU, then open node 402 (512 B) -> evicts 401 (bid 11).
        let (_, _) = open_node(4, 400, 512);
        handles.lock().unwrap().remove(&4);
        let (_, bid3) = open_node(5, 402, 512);
        assert_eq!(bid3, 12);
        assert_eq!(*closed_bids.lock().unwrap(), vec![11]);

        // 5. Clear cache while handle 5 (node 402) is still open: 400 (bid 10) closes now,
        //    402 (bid 12) stays alive until handle 5 is released.
        pool.clear_cache();
        assert_eq!(*closed_bids.lock().unwrap(), vec![11, 10]);
        handles.lock().unwrap().remove(&5);
        assert_eq!(*closed_bids.lock().unwrap(), vec![11, 10, 12]);
    }

    #[test]
    fn lookup_blob_metadata_caches_inodes_and_defers_integrity_check_to_open() {
        let tmp = TempDir::new().unwrap();
        let store = CasStore::new(tmp.path().join("blobs"));
        let payload = b"deferred verification payload";
        let cid = store.write_verified_blob(payload).unwrap();
        let hex = encode_hex(&cid);

        let resolver = CasResolver::new(store.clone(), Vec::new());
        let first = resolver
            .lookup_blob_metadata(cid[0], &hex)
            .unwrap()
            .expect("metadata lookup should succeed");
        let second = resolver
            .lookup_blob_metadata(cid[0], &hex)
            .unwrap()
            .expect("cached metadata lookup should succeed");
        assert_eq!(first.ino, second.ino);
        assert_eq!(first.size, payload.len() as u64);

        // Corrupt on disk after metadata lookup: FUSE_OPEN's open_verified_backing_file still fails closed!
        fs::write(&first.path, b"CORRUPTED ON DISK!!!!!!!!!!!!").unwrap();
        assert!(matches!(
            open_verified_backing_file(&first, true),
            Err(BootError::IntegrityMismatch { .. })
        ));
    }

    #[test]
    fn direct_disk_passthrough_skips_memfd_and_falls_back_to_memfd_or_direct_when_rejected() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let tmp = TempDir::new().unwrap();
        let disk_path = tmp.path().join("disk.bin");
        let memfd_path = tmp.path().join("memfd-sim.bin");
        fs::write(&disk_path, [0x11u8; 4096]).unwrap();
        fs::write(&memfd_path, [0x22u8; 4096]).unwrap();

        type Closer = Box<dyn Fn(i32) + Send + Sync>;
        // Tiny 2 KiB memfd budget: 4 KiB files would evict immediately if charged as memfd_bytes,
        // proving direct on-disk registrations consume 0 bytes of memfd budget.
        let pool: InodePassthroughPool<Closer> = InodePassthroughPool::with_cache_limits(8, 2048);
        let handles: Mutex<HashMap<u64, Arc<CasOpenMode<Closer>>>> = Mutex::new(HashMap::new());
        let closed_bids: Arc<Mutex<Vec<i32>>> = Arc::new(Mutex::new(Vec::new()));
        let memfd_calls = AtomicUsize::new(0);

        // 1. Direct disk passthrough succeeds: memfd builder is NEVER called, and 0 memfd budget
        //    is charged so a 4 KiB file stays cached inside a 2 KiB memfd-fallback pool.
        for (fh, ino, bid) in [(1u64, 500u64, 71i32), (2u64, 501u64, 72i32)] {
            let closed = Arc::clone(&closed_bids);
            let (flags, got_bid, used_memfd) = pool
                .acquire_or_open_with_memfd_fallback(
                    ino,
                    || File::open(&disk_path).map_err(|e| BootError::io(&disk_path, e)),
                    || {
                        memfd_calls.fetch_add(1, Ordering::SeqCst);
                        let f =
                            File::open(&memfd_path).map_err(|e| BootError::io(&memfd_path, e))?;
                        Ok(Some((f, 4096)))
                    },
                    |_| Some(bid),
                    move || Box::new(move |b| closed.lock().unwrap().push(b)),
                    |mode| {
                        assert!(mode.direct_file().is_none());
                        handles.lock().unwrap().insert(fh, Arc::new(mode));
                    },
                )
                .unwrap();
            assert_eq!(flags, FOPEN_PASSTHROUGH);
            assert_eq!(got_bid, bid);
            assert!(!used_memfd);
            handles.lock().unwrap().remove(&fh);
        }
        assert_eq!(memfd_calls.load(Ordering::SeqCst), 0);
        // Both 4 KiB disk backings remain warm despite max_memfd_bytes == 2048!
        assert!(closed_bids.lock().unwrap().is_empty());

        // 2. Stacked-FS simulation: reject first FD (disk), accept second FD (sealed memfd).
        let mut attempt = 0usize;
        let closed = Arc::clone(&closed_bids);
        let (flags_fb, bid_fb, used_memfd_fb) = pool
            .acquire_or_open_with_memfd_fallback(
                502,
                || File::open(&disk_path).map_err(|e| BootError::io(&disk_path, e)),
                || {
                    memfd_calls.fetch_add(1, Ordering::SeqCst);
                    let f = File::open(&memfd_path).map_err(|e| BootError::io(&memfd_path, e))?;
                    Ok(Some((f, 1024)))
                },
                |_| {
                    attempt += 1;
                    if attempt == 1 { None } else { Some(73) }
                },
                move || Box::new(move |b| closed.lock().unwrap().push(b)),
                |mode| {
                    handles.lock().unwrap().insert(3, Arc::new(mode));
                },
            )
            .unwrap();
        assert_eq!(flags_fb, FOPEN_PASSTHROUGH);
        assert_eq!(bid_fb, 73);
        assert!(used_memfd_fb);
        assert_eq!(memfd_calls.load(Ordering::SeqCst), 1);
        handles.lock().unwrap().remove(&3);
        assert!(closed_bids.lock().unwrap().is_empty());

        // 3. Total passthrough rejection falls back to Direct (FOPEN_KEEP_CACHE, bid == 0).
        let (flags_dir, bid_dir, used_memfd_dir) = pool
            .acquire_or_open_with_memfd_fallback(
                503,
                || File::open(&disk_path).map_err(|e| BootError::io(&disk_path, e)),
                || {
                    let f = File::open(&memfd_path).map_err(|e| BootError::io(&memfd_path, e))?;
                    Ok(Some((f, 1024)))
                },
                |_| None,
                || Box::new(|_| {}),
                |mode| {
                    assert!(mode.direct_file().is_some());
                    handles.lock().unwrap().insert(4, Arc::new(mode));
                },
            )
            .unwrap();
        assert_eq!(flags_dir, FOPEN_KEEP_CACHE);
        assert_eq!(bid_dir, 0);
        assert!(!used_memfd_dir);
    }

    #[test]
    fn open_verified_disk_blob_caches_verification_stamp_and_detects_replacement() {
        let tmp = TempDir::new().unwrap();
        let store = CasStore::new(tmp.path().join("blobs"));
        let payload = vec![0x7au8; 128 * 1024]; // > 64 KiB exercises 256 KiB streaming buffer
        let cid = store.write_verified_blob(&payload).unwrap();
        let hex = encode_hex(&cid);

        let resolver = CasResolver::new(store.clone(), Vec::new());
        let entry = resolver
            .lookup_blob_metadata(cid[0], &hex)
            .unwrap()
            .expect("metadata lookup should succeed");

        // 1. First open stream-verifies BLAKE3 and caches the file stamp.
        let mut f1 = resolver.open_verified_disk_blob(&entry).unwrap();
        let mut got = Vec::new();
        f1.read_to_end(&mut got).unwrap();
        assert_eq!(got, payload);
        drop(f1);

        // 2. Warm re-open hits cached verification stamp cleanly.
        let mut f2 = resolver.open_verified_disk_blob(&entry).unwrap();
        let mut head = [0u8; 16];
        f2.read_exact(&mut head).unwrap();
        assert_eq!(&head, &payload[..16]);
        drop(f2);

        // 3. Atomic replacement (different inode) or size/mtime change invalidates the stamp
        //    and fails closed with IntegrityMismatch.
        let replacement = tmp.path().join("tampered.tmp");
        let mut bad = payload;
        bad[0] ^= 0xff;
        fs::write(&replacement, &bad).unwrap();
        fs::rename(&replacement, &entry.path).unwrap();
        assert!(matches!(
            resolver.open_verified_disk_blob(&entry),
            Err(BootError::IntegrityMismatch { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn fetch_via_uxp_agent_socket_reassembles_multi_chunk_large_blob() {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;

        let (mut client_stream, mut server_stream) = UnixStream::pair().unwrap();

        let total_len: usize = 18 * 1024 * 1024 + 4321;
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..total_len)
                .map(|i| ((i.wrapping_mul(29) ^ (i >> 10)) & 0xFF) as u8)
                .collect(),
        );
        let server_payload = Arc::clone(&payload);

        let handle = std::thread::spawn(move || {
            let mut reader = BufReader::new(server_stream.try_clone().unwrap());
            let mut requests = 0usize;
            let mut line = String::new();
            loop {
                line.clear();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 {
                    break;
                }
                requests += 1;
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                assert_eq!(req["cmd"], "read");
                assert_eq!(req["peer"], "mac");
                assert_eq!(req["path"], "fs/os/images/root.erofs");
                let offset = req["offset"].as_u64().unwrap() as usize;
                let length = req["length"].as_u64().unwrap() as usize;
                let start = offset.min(server_payload.len());
                let end = start.saturating_add(length).min(server_payload.len());
                let resp = serde_json::json!({
                    "ok": true,
                    "result": {
                        "data_b64": B64.encode(&server_payload[start..end]),
                        "total_size": server_payload.len() as u64,
                    }
                });
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                assert!(
                    out.len() < 32 * 1024 * 1024,
                    "each chunk JSON line must stay well under 32 MiB"
                );
                server_stream.write_all(out.as_bytes()).unwrap();
                server_stream.flush().unwrap();
            }
            requests
        });

        let target = parse_uxp_sock_target("peer/mac/fs/os", "images/root.erofs").unwrap();
        let fetched = fetch_via_uxp_agent_stream(
            &mut client_stream,
            Path::new("/tmp/mock-agent.sock"),
            &target,
            "images/root.erofs",
        )
        .unwrap();
        drop(client_stream);
        let req_count = handle.join().unwrap();

        assert_eq!(req_count, 19); // 18 full 1 MiB chunks + remainder
        assert_eq!(fetched.len(), payload.len());
        assert_eq!(fetched, *payload);
    }

    #[cfg(unix)]
    #[test]
    fn fetch_slots_bound_requests_across_threads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let now = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..UXP_FETCH_MAX_IN_FLIGHT * 3 {
                s.spawn(|| {
                    let _slot = FetchSlot::acquire();
                    peak.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    now.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        assert!(peak.load(Ordering::SeqCst) <= UXP_FETCH_MAX_IN_FLIGHT);
    }

    #[cfg(unix)]
    #[test]
    fn fetch_via_uxp_agent_socket_pipelines_parallel_chunks_with_progress() {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        // Keep Unix socket path short (< 104 bytes on macOS) via `/tmp`.
        let sock_dir = tempfile::Builder::new()
            .prefix("uxp-par-")
            .tempdir_in("/tmp")
            .unwrap();
        let sock_path = sock_dir.path().join("ctl.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();

        // 25 MiB + 777 bytes -> 26 chunks (25 x 1 MiB + 1 remainder), exercising 1 initial RTT
        // + concurrent worker range reads across pooled control connections.
        let total_len: usize = 25 * 1024 * 1024 + 777;
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..total_len)
                .map(|i| ((i.wrapping_mul(37) ^ (i >> 11) ^ (i >> 3)) & 0xFF) as u8)
                .collect(),
        );

        let accepted_conns = Arc::new(AtomicUsize::new(0));
        let total_requests = Arc::new(AtomicUsize::new(0));
        let server_done = Arc::new( std::sync::atomic::AtomicBool::new(false) );

        let srv_payload = Arc::clone(&payload);
        let srv_conns = Arc::clone(&accepted_conns);
        let srv_reqs = Arc::clone(&total_requests);
        let srv_done = Arc::clone(&server_done);

        let accept_thread = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while !srv_done.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if srv_done.load(Ordering::Relaxed) {
                            break;
                        }
                        srv_conns.fetch_add(1, Ordering::SeqCst);
                        let p = Arc::clone(&srv_payload);
                        let reqs = Arc::clone(&srv_reqs);
                        workers.push(std::thread::spawn(move || {
                            let mut reader = BufReader::new(stream.try_clone().unwrap());
                            let mut line = String::new();
                            loop {
                                line.clear();
                                let Ok(n) = reader.read_line(&mut line) else {
                                    break;
                                };
                                if n == 0 {
                                    break;
                                }
                                reqs.fetch_add(1, Ordering::SeqCst);
                                let req: serde_json::Value =
                                    serde_json::from_str(line.trim()).unwrap();
                                assert_eq!(req["cmd"], "read");
                                assert_eq!(req["peer"], "mac");
                                assert_eq!(req["path"], "fs/os/ukis/minos-gen12.efi");
                                let offset = req["offset"].as_u64().unwrap() as usize;
                                let length = req["length"].as_u64().unwrap() as usize;
                                // Small delay so parallel worker sockets overlap in flight.
                                std::thread::sleep(Duration::from_millis(15));
                                let start = offset.min(p.len());
                                let end = start.saturating_add(length).min(p.len());
                                let resp = serde_json::json!({
                                    "ok": true,
                                    "result": {
                                        "data_b64": B64.encode(&p[start..end]),
                                        "total_size": p.len() as u64,
                                    }
                                });
                                let mut out = serde_json::to_string(&resp).unwrap();
                                out.push('\n');
                                if stream.write_all(out.as_bytes()).is_err() {
                                    break;
                                }
                                let _ = stream.flush();
                            }
                        }));
                    }
                    Err(_) => break,
                }
            }
            for w in workers {
                let _ = w.join();
            }
        });

        let progress_events: Mutex<Vec<(u64, Option<u64>)>> = Mutex::new(Vec::new());
        let progress_cb = |done: u64, total: Option<u64>| {
            progress_events.lock().unwrap().push((done, total));
        };
        let source = format!("uxp-sock://{}::peer/mac/fs/os", sock_path.display());
        let fetched = fetch_upstream_object_with_progress(
            &source,
            "ukis/minos-gen12.efi",
            Some(&progress_cb),
        )
        .unwrap();

        server_done.store(true, Ordering::SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&sock_path);
        accept_thread.join().unwrap();

        assert_eq!(fetched.len(), payload.len());
        assert_eq!(fetched, *payload);
        assert_eq!(total_requests.load(Ordering::SeqCst), 26);
        assert!(
            accepted_conns.load(Ordering::SeqCst) >= 2,
            "expected multiple parallel control socket streams, got {}",
            accepted_conns.load(Ordering::SeqCst)
        );
        let events = progress_events.into_inner().unwrap();
        assert_eq!(events.len(), 26);
        assert!(
            events
                .iter()
                .any(|&(done, tot)| done == total_len as u64 && tot == Some(total_len as u64)),
            "expected final progress callback to reach total size, got {events:?}"
        );
    }
}
