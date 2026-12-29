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

use crate::app::model::Track;
use std::hash::Hasher;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use fnv::FnvHasher;
use serde::{Deserialize, Serialize};

use crate::adapters::storage::write_whole;

/// Bump when the stored format changes; old entries are then ignored.
const VERSION: &str = "v1";
/// Entries kept; the oldest go first. Pages are a few tens of KB.
const MAX_ENTRIES: usize = 2000;
const PRUNE_EVERY: u32 = 100;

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
    let mut hasher = FnvHasher::default();
    hasher.write(key.as_bytes());
    hasher.finish()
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
        let _ = write_whole(file, bytes);
        if self.writes.fetch_add(1, Ordering::Relaxed) % PRUNE_EVERY == PRUNE_EVERY - 1 {
            self.prune();
        }
    }

    /// False if there was none.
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

/// Every Liked Song, kept as one list: a like or an unlike shifts every page, so
/// the stored pages alone would lose all but the first.
#[derive(Default, Serialize, Deserialize)]
pub struct LikedSongs {
    /// Each row, newest first; `None` when the song is unavailable.
    songs: Vec<Option<Track>>,
}

impl From<Vec<Option<Track>>> for LikedSongs {
    fn from(songs: Vec<Option<Track>>) -> Self {
        Self { songs }
    }
}

fn row_uri(row: &Option<Track>) -> &str {
    row.as_ref().map_or("", |t| &t.uri)
}

impl LikedSongs {
    pub fn count(&self) -> u32 {
        self.songs.len() as u32
    }

    pub fn total(&self) -> Duration {
        self.songs.iter().flatten().map(|t| t.duration).sum()
    }

    /// The count and newest song, as Liked Songs' own tag puts them.
    pub fn tag(&self) -> String {
        format!("{} {}", self.songs.len(), self.songs.first().map_or("", row_uri))
    }

    pub fn into_rows(self) -> Vec<Option<Track>> {
        self.songs
    }

    /// `read`, the rows from the top, completed with the ones here it hasn't
    /// reached: they're the same once as many are left after its last song as
    /// there were, since new songs only go on top.
    pub fn completed(&self, read: &[Option<Track>], count: usize) -> Option<Self> {
        let last = read.iter().rposition(|row| !row_uri(row).is_empty())?;
        let at = self.songs.iter().position(|row| row_uri(row) == row_uri(&read[last]))? + 1;
        let same = count.checked_sub(last + 1) == Some(self.songs.len() - at);
        same.then(|| read[..=last].iter().chain(&self.songs[at..]).cloned().collect::<Vec<_>>().into())
    }

    pub fn liked(&mut self, track: Track) {
        self.unliked(&track.uri);
        self.songs.insert(0, Some(track));
    }

    pub fn unliked(&mut self, gone: &str) {
        self.songs.retain(|row| row_uri(row) != gone);
    }
}
