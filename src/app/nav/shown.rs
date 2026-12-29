//! What is on screen: the store seen through where the user is.

use crate::app::model::{Album, Artist, Playlist, Track, LIKED_URI};
use crate::app::nav::filter::Sort;
use crate::app::nav::{LibraryMode, Pane, Screen};
use crate::app::settings::fit_width;
use crate::app::store::{rows_at, with_cursor, Cursor, Listing, Paged, Rows};
use crate::app::App;
use std::time::Duration;

#[cfg(test)]
use crate::app::ports::Page;

impl App {
    pub fn playlists(&self) -> Rows<'_, Playlist> {
        rows_at(&self.store.playlists, self.nav.lib_cursors[LibraryMode::Playlists.index()])
    }

    pub fn artists(&self) -> Rows<'_, Artist> {
        rows_at(&self.store.artists, self.nav.lib_cursors[LibraryMode::Artists.index()])
    }

    pub fn albums(&self) -> Rows<'_, Album> {
        rows_at(&self.store.albums, self.nav.lib_cursors[LibraryMode::Albums.index()])
    }

    /// Change a library list and where its cursor is, together.
    pub fn edit_playlists<R>(&mut self, change: impl FnOnce(&mut Paged<Playlist>) -> R) -> R {
        with_cursor(&mut self.store.playlists, &mut self.nav.lib_cursors[LibraryMode::Playlists.index()], change)
    }

    pub fn edit_artists<R>(&mut self, change: impl FnOnce(&mut Paged<Artist>) -> R) -> R {
        with_cursor(&mut self.store.artists, &mut self.nav.lib_cursors[LibraryMode::Artists.index()], change)
    }

    pub fn edit_albums<R>(&mut self, change: impl FnOnce(&mut Paged<Album>) -> R) -> R {
        with_cursor(&mut self.store.albums, &mut self.nav.lib_cursors[LibraryMode::Albums.index()], change)
    }

    /// The track list on screen; empty when none is.
    pub fn songs(&self) -> &Listing<Track> {
        static NONE: Listing<Track> = Listing::empty();
        self.nav.list().and_then(|uri| self.store.get(uri)).unwrap_or(&NONE)
    }

    pub fn songs_mut(&mut self) -> Option<&mut Listing<Track>> {
        self.store.get_mut(self.nav.list()?)
    }

    pub fn track_cursor(&self) -> Cursor {
        self.nav.list().and_then(|uri| self.nav.cursors.get(uri)).copied().unwrap_or_default()
    }

    fn track_cursor_mut(&mut self) -> Option<&mut Cursor> {
        let uri = self.nav.list()?.to_string();
        Some(self.nav.cursors.entry(uri).or_default())
    }

    pub fn select_song(&mut self, at: usize) {
        if let Some(cursor) = self.track_cursor_mut() {
            cursor.selected = at;
        }
    }

    pub fn sort_songs_by(&mut self, sort: Option<Sort>) {
        if let Some(cursor) = self.track_cursor_mut() {
            cursor.sort = sort;
        }
    }

    /// A list on screen without a reply; under a stand-in address when none is open.
    #[cfg(test)]
    pub fn show_songs(&mut self, page: Page<Track>) {
        if self.nav.list().is_none() {
            self.nav.show_list("spotify:playlist:shown".into());
        }
        let uri = self.nav.list().expect("just shown").to_string();
        if self.store.get(&uri).is_none() {
            self.store.put(&uri, Listing::empty());
        }
        self.store.absorb(&uri, page);
    }

    /// The list on screen as it shows.
    pub fn rows(&self) -> Rows<'_, Track> {
        let Cursor { selected, sort } = self.track_cursor();
        Rows { list: self.songs(), selected, sort }
    }

    /// Change a list held and where its cursor is, together.
    pub fn edit_rows<R>(&mut self, uri: &str, change: impl FnOnce(&mut Paged<Track>) -> R) -> Option<R> {
        let list = self.store.get_mut(uri)?;
        let cursor = self.nav.cursors.entry(uri.to_string()).or_default();
        Some(with_cursor(list, cursor, change))
    }

    /// What an opened list told us: its song count, and its length once every
    /// song is loaded. 0 calls.
    pub fn opened_list_info(&self, uri: &str) -> Option<(u32, Option<Duration>)> {
        let on_screen = self.nav.list() == Some(uri);
        let list = if on_screen { self.songs() } else { self.store.held(uri)? };
        let complete = list.total > 0 && list.items.len() as u32 >= list.total;
        Some((list.total, complete.then(|| list.length())))
    }

    /// A list's name for display, from whatever is loaded: Liked Songs, the
    /// search, a playlist, album or artist. An album opened from search
    /// falls back to its tracks' album name while it's on screen.
    pub fn context_name(&self, uri: &str) -> Option<String> {
        if uri == LIKED_URI {
            return Some("Liked Songs".into());
        }
        if uri == "spotui:search" {
            return Some(match &self.search_query {
                Some(q) => format!("search “{q}”"),
                None => "search".into(),
            });
        }
        let named = |name: &str| Some(name.to_string());
        if let Some(p) = self.store.playlists.items.iter().find(|p| p.uri == uri) {
            return named(&p.name);
        }
        if let Some(a) = self.store.albums.items.iter().find(|a| a.uri == uri) {
            return named(&a.name);
        }
        if let Some(a) = self.store.artists.items.iter().find(|a| a.uri == uri) {
            return named(&a.name);
        }
        let shown = match &self.nav.screen {
            Screen::Artist(p) => Some(p),
            Screen::Tracks(_) | Screen::Settings { .. } => None,
        };
        for page in self.nav.pages.values().chain(shown) {
            if page.uri == uri {
                return Some(page.name.clone()).filter(|n| !n.is_empty());
            }
            if let Some(r) = self.store.discography(&page.uri).release(uri) {
                return named(&r.name);
            }
        }
        if uri.starts_with("spotify:album:") && self.nav.list() == Some(uri) {
            return self.songs().items.first().map(|t| t.album.clone()).filter(|a| !a.is_empty());
        }
        None
    }

    /// The library pane's width on screen. A small window shows less than was
    /// chosen, without forgetting it.
    pub fn library_width(&self) -> u16 {
        self.settings.lib_width.min(self.nav.lib_max)
    }

    /// Wider or narrower than what's shown. Pushing past what the window
    /// allows changes nothing.
    pub fn resize_library(&mut self, by: i32) {
        let shown = self.library_width();
        let next = fit_width(i32::from(shown) + by).min(self.nav.lib_max);
        if next != shown {
            self.settings.lib_width = next;
        }
    }
}

/// The song under the cursor, with `[2]` focused on a track list.
pub(in crate::app) fn picked_song(state: &App) -> Option<Track> {
    (state.nav.focus == Pane::Tracks && matches!(state.nav.screen, Screen::Tracks(_)))
        .then(|| state.rows().picked(state.nav.list_filter()).cloned())
        .flatten()
}
