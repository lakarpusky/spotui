//! Web API answers kept on disk, so a restart, or a revisit after the
//! in-memory caches expire, costs no calls. The Personal Tier quota is daily
//! and shared by the developer account, so a call not made is the only
//! sure saving.
//!
//! Keyed by request (path and query). An entry holds the raw JSON, its fetch
//! time, and optionally a tag (a playlist's `snapshot_id`, Liked Songs'
//! total) that must still match for the entry to count.
//!
//! Album art is kept beside them as downloaded. An image's URL never gets new
//! content, so it doesn't expire.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

/// Bump when the stored format changes; old entries are then ignored.
const VERSION: &str = "v1";
/// Entries kept; the oldest go first. Pages are a few tens of KB.
const MAX_ENTRIES: usize = 2000;
/// Prune once per this many writes.
const PRUNE_EVERY: u32 = 100;

/// How fresh a stored answer must be to use it.
#[derive(Clone, Copy, Debug)]
pub enum Fresh<'a> {
    /// Younger than this.
    For(Duration),
    /// Stored with this same tag, and younger than `max`.
    While { tag: &'a str, max: Duration },
    /// Always fetch (the answer is still stored).
    Refetch,
}

impl Fresh<'_> {
    fn tag(&self) -> Option<&str> {
        match self {
            Fresh::While { tag, .. } => Some(tag),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    key: String,
    /// Unix seconds.
    at: u64,
    #[serde(default)]
    tag: Option<String>,
    body: serde_json::Value,
}

pub struct DiskCache {
    dir: PathBuf,
    covers: PathBuf,
    writes: AtomicU32,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// FNV-1a: a stable file name per key (the key itself is checked on read).
fn hash(key: &str) -> u64 {
    key.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
}

impl DiskCache {
    pub fn open(root: &Path) -> Self {
        let dir = root.join(VERSION);
        let _ = std::fs::create_dir_all(&dir);
        let covers = root.join("covers");
        let _ = std::fs::create_dir_all(&covers);
        let cache = Self { dir, covers, writes: AtomicU32::new(0) };
        // Most sessions write too little to get there on their own.
        cache.prune();
        cache
    }

    fn file(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{:016x}.json", hash(key)))
    }

    pub fn get(&self, key: &str, fresh: Fresh) -> Option<serde_json::Value> {
        let max = match fresh {
            Fresh::For(max) | Fresh::While { max, .. } => max,
            Fresh::Refetch => return None,
        };
        let entry: Entry = serde_json::from_slice(&std::fs::read(self.file(key)).ok()?).ok()?;
        let young = now_secs().saturating_sub(entry.at) < max.as_secs();
        let tag_ok = fresh.tag().is_none_or(|t| entry.tag.as_deref() == Some(t));
        (entry.key == key && young && tag_ok).then_some(entry.body)
    }

    pub fn put(&self, key: &str, fresh: Fresh, body: &serde_json::Value) {
        let entry = Entry { key: key.into(), at: now_secs(), tag: fresh.tag().map(Into::into), body: body.clone() };
        let Ok(json) = serde_json::to_vec(&entry) else { return };
        self.write(&self.file(key), &json);
    }

    fn cover_file(&self, url: &str) -> PathBuf {
        self.covers.join(format!("{:016x}.jpg", hash(url)))
    }

    pub fn cover(&self, url: &str) -> Option<Vec<u8>> {
        std::fs::read(self.cover_file(url)).ok()
    }

    pub fn put_cover(&self, url: &str, bytes: &[u8]) {
        self.write(&self.cover_file(url), bytes);
    }

    fn write(&self, file: &Path, bytes: &[u8]) {
        // Write then rename, so a crash never leaves half a file.
        let tmp = file.with_extension("tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
        if self.writes.fetch_add(1, Ordering::Relaxed) % PRUNE_EVERY == PRUNE_EVERY - 1 {
            self.prune();
        }
    }

    /// Drop a stored answer; false if there was none.
    pub fn forget(&self, key: &str) -> bool {
        std::fs::remove_file(self.file(key)).is_ok()
    }

    pub fn clear(&self) {
        for dir in [&self.dir, &self.covers] {
            let Ok(dir) = std::fs::read_dir(dir) else { continue };
            for entry in dir.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Keep the newest `MAX_ENTRIES` of each.
    fn prune(&self) {
        Self::prune_dir(&self.dir);
        Self::prune_dir(&self.covers);
    }

    fn prune_dir(dir: &Path) {
        let Ok(dir) = std::fs::read_dir(dir) else { return };
        let mut files: Vec<(SystemTime, PathBuf)> =
            dir.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        if files.len() <= MAX_ENTRIES {
            return;
        }
        files.sort();
        for (_, path) in &files[..files.len() - MAX_ENTRIES] {
            let _ = std::fs::remove_file(path);
        }
    }
}
