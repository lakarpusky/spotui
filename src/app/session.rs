//! Where spotui was left, for the next start: the song, the page and the
//! library panel. A search isn't kept: it opens on Liked Songs.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::filter::{ReleaseFilter, Sort};
use super::model::{Track, Uri};
use super::state::LibraryMode;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub song: Option<Song>,
    pub page: Shown,
    /// What Esc goes back to from the page.
    pub trail: Vec<Uri>,
    /// The artist page shown, and those Esc or `g` lead to.
    pub artists: Vec<ArtistView>,
    pub library: LibraryMode,
    /// The row under the library's cursor.
    pub library_row: Option<Uri>,
    pub library_filters: [String; 3],
    pub library_focused: bool,
}

/// What the main panel showed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shown {
    #[default]
    Home,
    List {
        uri: Uri,
        /// The song under the cursor, and its place.
        song: Option<Uri>,
        at: usize,
        name_filter: String,
        sort: Option<Sort>,
    },
    Artist(Uri),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Song {
    pub track: Track,
    pub position_ms: u64,
    /// The list it plays from, and what's needed to go on in it.
    pub context: Uri,
    pub name: Option<String>,
    pub queue: Vec<Track>,
    pub at: usize,
    pub total: u32,
    pub skipped: i32,
    pub sort: Option<Sort>,
    pub play_order: Vec<usize>,
    pub shuffle_order: Vec<usize>,
    pub shuffle_cursor: usize,
    pub trail: Vec<Uri>,
    pub search_query: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistView {
    pub uri: Uri,
    pub name: String,
    pub filter: ReleaseFilter,
    pub name_filter: String,
    pub sort: Option<Sort>,
    /// The card under the cursor.
    pub at: usize,
}

/// What's restored once the reply it needs is in.
#[derive(Default)]
pub struct Pending {
    /// A playlist whose songs wait for the playlist list: with its
    /// `snapshot_id` known, the stored ones serve.
    pub list: Option<Uri>,
    /// The track list's cursor: (list, song, place).
    pub song: Option<(Uri, Uri, usize)>,
    /// An artist page's type filter and cursor, set on its first releases:
    /// filtering earlier would read the filter's own listing.
    pub artists: HashMap<Uri, (ReleaseFilter, usize)>,
    pub library_row: Option<Uri>,
    /// The last session's song is loaded paused: failing, it mustn't start
    /// another.
    pub held: bool,
}
