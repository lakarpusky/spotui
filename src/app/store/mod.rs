//! What Spotify told us, once: the library lists, every track list by its
//! address (the one on screen, the one kept for coming back and the one being
//! edited are the same), releases, search results, covers and what's saved.

use crate::app::filter::plain;
use crate::app::model::{Album, Artist, Cover, Loadable, Playlist, SearchResults, Track, Uri, LIKED_URI};
use crate::app::ports::Page;
pub use listing::{rows_at, step, with_cursor, Cursor, Listing, Paged, Rows};
use lru::LruCache;
pub use releases::Discography;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

mod listing;
mod releases;

/// Covers kept in memory (each ~12 KB), least recently used out first.
const COVER_CACHE_CAP: NonZeroUsize = NonZeroUsize::MIN.saturating_add(511);

/// Track lists kept.
const LISTS_CAP: NonZeroUsize = NonZeroUsize::MIN.saturating_add(31);

/// The results of the query in the search box.
#[derive(Default)]
pub struct Search {
    pub results: Loadable<SearchResults>,
    /// Results the search has in total (loaded lazily, a page at a time).
    pub total: u32,
    /// Raw results consumed so far, repeats included: the next page's offset.
    pub fetched: u32,
    pub loading_more: bool,
}

struct Held {
    songs: Listing<Track>,
    /// Changed in another app since: `g` and Esc still show it, opening it reads it again.
    stale: bool,
}

pub struct Store {
    pub playlists: Listing<Playlist>,
    pub artists: Listing<Artist>,
    pub albums: Listing<Album>,
    /// The track lists seen, least recently used first out.
    lists: LruCache<Uri, Held>,
    /// By artist, one for each page kept.
    pub releases: HashMap<Uri, Discography>,
    pub search: Search,
    /// Albums saved, artists followed and songs liked (true) or not (false), as checked or
    /// edited this session; the loaded lists answer the rest.
    pub saved: HashMap<Uri, bool>,
    /// Playlist lengths; `None` when too long or it couldn't be worked out.
    pub playlist_lengths: Timed<Option<Duration>>,
    /// Artists' release counts (albums + singles), from their first release page.
    pub release_totals: Timed<u32>,
    /// Decoded album art keyed by URL.
    pub covers: LruCache<Uri, Cover>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            playlists: Listing::empty(),
            artists: Listing::empty(),
            albums: Listing::empty(),
            lists: LruCache::new(LISTS_CAP),
            releases: HashMap::new(),
            search: Search::default(),
            saved: HashMap::new(),
            // Playlists can be edited elsewhere; release counts rarely change.
            // Long: opening a playlist refreshes it for free, so this only
            // keeps the background lane from re-polling every row.
            playlist_lengths: Timed::new(Duration::from_secs(24 * 60 * 60)),
            release_totals: Timed::new(Duration::from_secs(24 * 60 * 60)),
            covers: LruCache::new(COVER_CACHE_CAP),
        }
    }
}

impl Store {
    /// The artist's releases, empty when none are here.
    pub fn discography(&self, uri: &str) -> &Discography {
        static NONE: std::sync::LazyLock<Discography> = std::sync::LazyLock::new(Discography::default);
        self.releases.get(uri).unwrap_or(&NONE)
    }

    /// Whatever is known of the list, its first page possibly still on the way.
    pub fn get(&self, uri: &str) -> Option<&Listing<Track>> {
        self.lists.peek(uri).map(|held| &held.songs)
    }

    pub fn get_mut(&mut self, uri: &str) -> Option<&mut Listing<Track>> {
        self.lists.peek_mut(uri).map(|held| &mut held.songs)
    }

    /// The list is on screen again: the last to be dropped.
    pub fn show(&mut self, uri: &str) {
        self.lists.promote(uri);
    }

    /// The list, if it has songs to show.
    pub fn held(&self, uri: &str) -> Option<&Listing<Track>> {
        self.get(uri).filter(|songs| !songs.items.is_empty())
    }

    /// Held, and not changed elsewhere since: it opens as it is, however old.
    /// Age says nothing, as reading it again would only read the disk.
    pub fn fresh(&mut self, uri: &str) -> Option<&Listing<Track>> {
        let held = self.lists.get(uri)?;
        (!held.stale && !held.songs.items.is_empty()).then_some(&held.songs)
    }

    /// A list just read or asked for, in place of what was there.
    pub fn put(&mut self, uri: &str, songs: Listing<Track>) {
        self.lists.put(uri.into(), Held { songs, stale: false });
    }

    /// The next page of a list held.
    pub fn absorb(&mut self, uri: &str, page: Page<Track>) {
        let Some(held) = self.lists.get_mut(uri) else { return };
        if page.offset == 0 {
            held.stale = false;
        }
        held.songs.absorb(page);
    }

    pub fn outdate(&mut self, uri: &str) {
        if let Some(held) = self.lists.peek_mut(uri) {
            held.stale = true;
        }
    }

    pub fn is_outdated(&self, uri: &str) -> bool {
        self.lists.peek(uri).is_some_and(|held| held.stale && !held.songs.items.is_empty())
    }

    pub fn remove(&mut self, uri: &str) {
        self.lists.pop(uri);
    }
}

impl Store {
    /// An album saved or an artist followed, as far as anything here says.
    pub fn in_library(&self, uri: &str) -> bool {
        self.library_says(uri) == Some(true)
    }

    /// The same, `None` when nothing here can tell: not checked this session,
    /// and its list isn't fully loaded.
    pub fn library_says(&self, uri: &str) -> Option<bool> {
        if let Some(saved) = self.saved.get(uri) {
            return Some(*saved);
        }
        // For a song, no library list answers: `commands::changes::liked_says` reads Liked Songs.
        if uri.starts_with("spotify:track:") {
            return None;
        }
        let (listed, complete) = if uri.starts_with("spotify:artist:") {
            let l = &self.artists;
            (l.items.iter().any(|a| a.uri == uri), !l.items.is_empty() && !l.has_more())
        } else {
            let l = &self.albums;
            (l.items.iter().any(|a| a.uri == uri), !l.items.is_empty() && !l.has_more())
        };
        if listed {
            Some(true)
        } else {
            complete.then_some(false)
        }
    }
}

/// Values that cost extra API calls to work out, with when each was fetched.
/// A stale value still shows until the background refreshes it.
pub struct Timed<V> {
    map: HashMap<Uri, (V, Instant)>,
    ttl: Duration,
}

impl<V> Timed<V> {
    pub fn new(ttl: Duration) -> Self {
        Self { map: HashMap::new(), ttl }
    }

    pub fn get(&self, uri: &str) -> Option<&V> {
        self.map.get(uri).map(|(v, _)| v)
    }

    pub fn is_fresh(&self, uri: &str) -> bool {
        self.map.get(uri).is_some_and(|(_, at)| at.elapsed() < self.ttl)
    }

    pub fn remove(&mut self, uri: &str) {
        self.map.remove(uri);
    }

    pub fn put(&mut self, uri: &str, value: V) {
        self.map.insert(uri.into(), (value, Instant::now()));
    }

    #[cfg(test)]
    pub fn age(&mut self, uri: &str, by: Duration) {
        if let Some((_, at)) = self.map.get_mut(uri) {
            *at -= by;
        }
    }
}

impl Store {
    /// Whether a song is liked, as far as anything here says: `None` when Liked
    /// Songs isn't all here, so it could be further down.
    pub fn liked_says(&self, uri: &str) -> Option<bool> {
        if let Some(liked) = self.saved.get(uri) {
            return Some(*liked);
        }
        let songs = self.get(LIKED_URI)?;
        let whole = !songs.loading && !songs.failed && !songs.has_more() && songs.skipped == 0;
        if songs.items.iter().any(|t| t.uri == uri) {
            Some(true)
        } else {
            whole.then_some(false)
        }
    }

    pub fn playlists_where(&self, is: impl Fn(&str) -> bool) -> Vec<Playlist> {
        self.playlists.items.iter().filter(|p| is(&plain(&p.name))).cloned().collect()
    }

    /// A fully loaded playlist gives its exact stats for free.
    pub fn read_whole(&mut self, uri: &Uri, songs: usize, length: Duration) {
        if let Some(row) = self.playlists.items.iter_mut().find(|p| p.uri == *uri) {
            row.track_count = songs as u32;
            self.playlist_lengths.put(uri, Some(length));
        }
    }

    /// Release totals found on disk, where none is held yet.
    pub fn add_release_totals(&mut self, found: Vec<(Uri, u32)>) {
        for (uri, total) in found {
            if self.release_totals.get(&uri).is_none() {
                self.release_totals.put(&uri, total);
            }
        }
    }
}
