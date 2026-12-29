//! Only what the user chose: the screen and the way back from it, panes,
//! overlays, cursors, filters and sort. Spotify's data is in the store.

use crate::app::model::{Loadable, Release, ReleaseKind, SearchCategory, Uri};
use crate::app::nav::filter::{shows, ReleaseFilter, Sort};
use crate::app::settings::Row;
use crate::app::store::{step, Cursor};
use crate::app::store::{Discography, Listing};
use crate::app::sync::rest_then_page;
use crate::app::{App, Effect};
use std::collections::HashMap;
use std::ops::Deref;
use std::time::Duration;

pub mod filter;
pub mod open;
pub mod search;
pub mod shown;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Library,
    Tracks,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LibraryMode {
    #[default]
    Playlists,
    Artists,
    Albums,
}

impl LibraryMode {
    const ORDER: [Self; 3] = [Self::Playlists, Self::Artists, Self::Albums];

    /// The list `dir` steps away, wrapping: what `[` and `]` switch to.
    pub fn step(self, dir: i32) -> Self {
        let i = Self::ORDER.iter().position(|m| *m == self).unwrap_or(0) as i32;
        Self::ORDER[(i + dir).rem_euclid(Self::ORDER.len() as i32) as usize]
    }

    pub fn index(self) -> usize {
        Self::ORDER.iter().position(|m| *m == self).unwrap_or(0)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Playlists => "Playlists",
            Self::Artists => "Artists",
            Self::Albums => "Albums",
        }
    }
}

impl Pane {
    pub fn next(self) -> Self {
        match self {
            Self::Library => Self::Tracks,
            Self::Tracks => Self::Library,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Overlay {
    None,
    Search { query: String, category: SearchCategory, selected: usize },
    Command { input: String },
}

/// What the main panel shows.
pub enum Screen {
    Tracks(TrackScreen),
    Artist(ArtistPage),
    /// Index into `Row::ALL`, over what Esc comes back to.
    Settings {
        selected: usize,
        under: Under,
    },
}

/// What the settings were opened over.
pub enum Under {
    /// The track list stays loaded behind the page.
    List(TrackScreen),
    /// The artist page is kept with the others meanwhile.
    Artist(Uri),
}

/// A track list on screen.
#[derive(Default)]
pub struct TrackScreen {
    pub list: Option<Uri>,
    /// Name filter (`:/text`).
    pub filter: String,
    /// `:go:album`: the song to put the cursor on once it's in.
    pub find: Option<Uri>,
}

impl Default for Screen {
    fn default() -> Self {
        Self::Tracks(TrackScreen::default())
    }
}

pub struct Nav {
    pub focus: Pane,
    pub lib_mode: LibraryMode,
    pub overlay: Overlay,
    /// The floating key panel (`?`). Not modal: every key still works.
    pub keys_open: bool,
    /// The most this window shows of the library pane (`Action::Layout`).
    pub lib_max: u16,
    /// Too narrow for both panes: the focused one shows.
    pub one_pane: bool,
    /// Cards per row as last drawn (`Action::ArtistColumns`).
    pub artist_cols: u16,
    /// Each library list's cursor, by `LibraryMode::index`.
    pub lib_cursors: [Cursor; 3],
    /// Each library list's name filter (`:/text`), by `LibraryMode::index`.
    pub lib_filters: [String; 3],
    pub screen: Screen,
    /// What Esc goes back to, most recent last: the artist page an album was
    /// opened from, or the list `:go` left.
    pub back: Vec<Uri>,
    /// Artist pages left this session, so revisiting one is instant.
    pub pages: HashMap<Uri, ArtistPage>,
    /// Where each track list's cursor is, and its order.
    pub cursors: HashMap<Uri, Cursor>,
    /// How the open `:` command is being typed.
    pub typing: Typing,
    /// The playlist `:remove` waits on Enter to remove, and its prompt. The
    /// command line stays open meanwhile; editing or closing it calls it off.
    pub confirm: Option<(Uri, String)>,
}

impl Nav {
    pub fn new(lib_max: u16) -> Self {
        Self {
            focus: Pane::Tracks,
            lib_mode: LibraryMode::Playlists,
            overlay: Overlay::None,
            keys_open: false,
            lib_max,
            one_pane: false,
            artist_cols: 1,
            lib_cursors: Default::default(),
            lib_filters: Default::default(),
            screen: Screen::default(),
            back: Vec::new(),
            pages: HashMap::new(),
            cursors: HashMap::new(),
            typing: Typing::default(),
            confirm: None,
        }
    }

    pub fn lib_filter(&self) -> &str {
        &self.lib_filters[self.lib_mode.index()]
    }

    fn tracks(&self) -> Option<&TrackScreen> {
        match &self.screen {
            Screen::Tracks(t) | Screen::Settings { under: Under::List(t), .. } => Some(t),
            Screen::Artist(_) | Screen::Settings { .. } => None,
        }
    }

    fn tracks_mut(&mut self) -> Option<&mut TrackScreen> {
        match &mut self.screen {
            Screen::Tracks(t) | Screen::Settings { under: Under::List(t), .. } => Some(t),
            Screen::Artist(_) | Screen::Settings { .. } => None,
        }
    }

    /// The track list in the main panel, or behind the settings.
    pub fn list(&self) -> Option<&str> {
        self.tracks()?.list.as_deref()
    }

    pub fn list_filter(&self) -> &str {
        self.tracks().map_or("", |t| &t.filter)
    }

    pub fn set_list_filter(&mut self, filter: String) {
        if let Some(t) = self.tracks_mut() {
            t.filter = filter;
        }
    }

    /// The song `:go:album` is still looking for in the list on screen.
    pub fn finding(&self) -> Option<&str> {
        self.tracks()?.find.as_deref()
    }

    pub fn set_finding(&mut self, song: Option<Uri>) {
        if let Some(t) = self.tracks_mut() {
            t.find = song;
        }
    }

    /// Put the track list `uri` in the main panel, unfiltered.
    pub fn show_list(&mut self, uri: Uri) {
        self.screen = Screen::Tracks(TrackScreen { list: Some(uri), ..Default::default() });
    }
}

/// How the open `:` command is being entered.
#[derive(Clone, Copy, Debug, Default)]
pub struct Typing {
    keys: u32,
    /// Waits between keys, each counted up to `PAUSE`.
    waited: Duration,
}

impl Typing {
    /// A key every 40 ms is 300 words a minute: no hand keeps that up.
    const HAND: Duration = Duration::from_millis(40);
    /// So one long pause can't make up for keys that come all at once.
    const PAUSE: Duration = Duration::from_millis(100);

    pub fn key(&mut self, waited: Duration) {
        self.keys += 1;
        self.waited += waited.min(Self::PAUSE);
    }

    pub fn by_machine(self) -> bool {
        self.waited < Self::HAND * self.keys
    }
}

pub(in crate::app) fn move_selection(state: &mut App, delta: i32) -> Vec<Effect> {
    let before = cursor(state);
    if let Overlay::Search { selected, .. } = &mut state.nav.overlay {
        let search = &state.store.search;
        let Loadable::Loaded(res) = &search.results else { return vec![] };
        *selected = step(*selected, res.len(), delta, search.fetched >= search.total);
    } else {
        match state.nav.focus {
            Pane::Library => {
                move_library(state, delta);
                state.pending.library_row = None; // the user is choosing now
            }
            Pane::Tracks => match &mut state.nav.screen {
                Screen::Artist(page) => {
                    page.move_rows(state.store.discography(&page.uri), delta, state.nav.artist_cols as usize)
                }
                Screen::Tracks(_) => {
                    if !state.songs().items.is_empty() {
                        state.nav.set_finding(None); // the user is choosing now
                        state.pending.song = None;
                    }
                    let to = state.rows().moved(state.nav.list_filter(), delta);
                    state.select_song(to);
                }
                Screen::Settings { selected, .. } => *selected = step(*selected, Row::ALL.len(), delta, true),
            },
        }
    }
    rest_then_page(state, before)
}

/// The library list on screen's cursor, moved among what its filter shows.
pub(in crate::app) fn move_library(state: &mut App, delta: i32) {
    let f = state.nav.lib_filter();
    let to = match state.nav.lib_mode {
        LibraryMode::Playlists => state.playlists().moved(f, delta),
        LibraryMode::Artists => state.artists().moved(f, delta),
        LibraryMode::Albums => state.albums().moved(f, delta),
    };
    state.nav.lib_cursors[state.nav.lib_mode.index()].selected = to;
}

/// The search is open: its keys never reach the list hidden behind it.
pub(in crate::app) fn searching(state: &App) -> bool {
    matches!(state.nav.overlay, Overlay::Search { .. })
}

/// Which list the keys move, and where it is.
pub(in crate::app) fn cursor(state: &App) -> (u8, usize) {
    if let (Overlay::Search { selected, .. }, Loadable::Loaded(_)) = (&state.nav.overlay, &state.store.search.results) {
        return (0, *selected);
    }
    match state.nav.focus {
        Pane::Library => match state.nav.lib_mode {
            LibraryMode::Playlists => (1, state.nav.lib_cursors[0].selected),
            LibraryMode::Artists => (2, state.nav.lib_cursors[1].selected),
            LibraryMode::Albums => (3, state.nav.lib_cursors[2].selected),
        },
        Pane::Tracks => match &state.nav.screen {
            Screen::Artist(page) => (4, page.selected),
            Screen::Tracks(_) => (5, state.track_cursor().selected),
            Screen::Settings { selected, .. } => (6, *selected),
        },
    }
}

/// An artist page as the user left it; its releases are in the store.
pub struct ArtistPage {
    pub uri: Uri,
    /// From the row it was opened from (library or search): no call.
    pub name: String,
    /// Index into `choices()`.
    pub selected: usize,
    pub filter: ReleaseFilter,
    /// Name filter (`:/text`), on top of `filter`.
    pub name_filter: String,
    /// `:sort`, over what the filters keep.
    pub sort: Option<Sort>,
}

/// A page with its releases: what the filters make of them.
pub struct ArtistShown<'a> {
    pub page: &'a ArtistPage,
    pub data: &'a Discography,
}

impl Deref for ArtistShown<'_> {
    type Target = ArtistPage;

    fn deref(&self) -> &ArtistPage {
        self.page
    }
}

impl<'a> ArtistShown<'a> {
    pub fn source(&self) -> Option<ReleaseKind> {
        self.data.source(self.page.filter)
    }

    pub fn shown(&self) -> Option<&'a Listing<Release>> {
        self.data.shown(self.page.filter)
    }

    pub fn shown_read(&self) -> bool {
        self.data.shown_read(self.page.filter)
    }

    pub fn fully_loaded(&self) -> bool {
        self.data.fully_loaded(self.page.filter)
    }

    pub fn total_known(&self) -> bool {
        self.data.total_known(self.page.filter)
    }

    /// Indexes into `shown()` in display order: albums, singles & EPs,
    /// compilations; filtered, only what the filter keeps. Sorted, once all of
    /// that is here.
    pub fn choices(&self) -> Vec<usize> {
        let Some(list) = self.shown() else { return vec![] };
        let keeps = |r: &Release| self.filter.keeps(r) && shows(r, &self.name_filter);
        let mut idx: Vec<usize> = (0..list.items.len()).filter(|&i| keeps(&list.items[i])).collect();
        if self.filter == ReleaseFilter::All {
            let rank = |k: ReleaseKind| ReleaseKind::ORDER.iter().position(|o| *o == k);
            idx.sort_by_key(|&i| rank(list.items[i].kind));
        }
        if let Some(sort) = self.sort.filter(|_| self.fully_loaded()) {
            idx.sort_by(|&a, &b| sort.order(&list.items[a], &list.items[b]));
        }
        idx
    }
}

impl ArtistPage {
    pub fn new(uri: Uri, name: String) -> Self {
        Self { uri, name, selected: 0, filter: ReleaseFilter::All, name_filter: String::new(), sort: None }
    }

    pub fn with<'a>(&'a self, data: &'a Discography) -> ArtistShown<'a> {
        ArtistShown { page: self, data }
    }

    pub fn select(&mut self, data: &Discography, uri: &str) {
        let shown = self.with(data);
        let Some(list) = shown.shown() else { return };
        if let Some(i) = shown.choices().iter().position(|&i| list.items[i].uri == uri) {
            self.selected = i;
        }
    }

    /// Move by card rows in a `cols`-wide grid, keeping the column.
    pub fn move_rows(&mut self, data: &Discography, rows: i32, cols: usize) {
        let shown = self.with(data);
        let (n, wrap) = (shown.choices().len(), shown.fully_loaded());
        if n == 0 {
            return;
        }
        let cols = cols.max(1);
        let mut i = self.selected.min(n - 1);
        for _ in 0..rows.unsigned_abs() {
            let col = i % cols;
            i = if rows > 0 {
                if i / cols + 1 < n.div_ceil(cols) {
                    (i + cols).min(n - 1)
                } else if wrap {
                    col
                } else {
                    break;
                }
            } else if i >= cols {
                i - cols
            } else if wrap {
                ((n - 1) / cols * cols + col).min(n - 1)
            } else {
                break;
            };
        }
        self.selected = i;
    }
}
