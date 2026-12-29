//! Every Spotify track list, once, by its address: the one on screen, the one
//! kept for coming back and the one being edited are the same.

mod listing;

use std::num::NonZeroUsize;

use lru::LruCache;

use super::model::{Track, Uri};
use super::ports::Page;
pub use listing::{step, Cursor, Listing, Paged, Rows};

struct Held {
    songs: Listing<Track>,
    /// Changed in another app since: `g` and Esc still show it, opening it reads it again.
    stale: bool,
}

/// The track lists seen, least recently used first out.
pub struct Store {
    lists: LruCache<Uri, Held>,
}

impl Default for Store {
    fn default() -> Self {
        Self { lists: LruCache::new(NonZeroUsize::MIN.saturating_add(31)) }
    }
}

impl Store {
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
        self.lists.put(uri.to_string(), Held { songs, stale: false });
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
