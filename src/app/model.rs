//! Domain entities. Pure data — no I/O, no framework types.

use std::time::Duration;

pub type Uri = String;

/// Sentinel context for the user's saved tracks ("Liked Songs"), which isn't a
/// real playlist in the API. (Only referenced by the live adapters.)
#[allow(dead_code)]
pub const LIKED_URI: &str = "spotui:liked";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub uri: Uri,
    pub title: String,
    pub artists: Vec<String>,
    pub artist_uri: Option<Uri>,
    pub album: String,
    pub duration: Duration,
    /// Album-art thumbnail URL, if the source carried one.
    pub cover_url: Option<Uri>,
}

/// A decoded album-art thumbnail: a square RGB grid the UI renders as
/// half-blocks. Side length is small (source is downscaled on decode).
#[derive(Clone, Debug)]
pub struct Cover {
    pub side: u16,
    pub pixels: Vec<(u8, u8, u8)>,
}

impl Track {
    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artist {
    pub uri: Uri,
    pub name: String,
    pub genres: Vec<String>,
    pub discography: Discography,
}

/// How many releases an artist has, counted in the background.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Discography {
    #[default]
    Unknown,
    Counted { albums: u32, singles: u32 },
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Album {
    pub uri: Uri,
    pub name: String,
    pub artist: String,
    pub cover_url: Option<Uri>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playlist {
    pub uri: Uri,
    pub name: String,
    pub track_count: u32,
    /// Total length. Spotify doesn't report it, so it's summed in the
    /// background; `None` until then. Zero means it couldn't be worked out.
    pub duration: Option<Duration>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatMode {
    #[default]
    Off,
    Context,
    Track,
}

impl RepeatMode {
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::Context,
            Self::Context => Self::Track,
            Self::Track => Self::Off,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchCategory {
    Songs,
    Artists,
    Albums,
}

/// Results of a search, typed by category so the UI can render the right fields.
#[derive(Clone, Debug)]
pub enum SearchResults {
    Tracks(Vec<Track>),
    Artists(Vec<Artist>),
    Albums(Vec<Album>),
}

impl SearchResults {
    /// Append a further page of the same category.
    pub fn extend(&mut self, more: SearchResults) {
        match (self, more) {
            (Self::Tracks(a), Self::Tracks(b)) => a.extend(b),
            (Self::Artists(a), Self::Artists(b)) => a.extend(b),
            (Self::Albums(a), Self::Albums(b)) => a.extend(b),
            _ => {}
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Tracks(v) => v.len(),
            Self::Artists(v) => v.len(),
            Self::Albums(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Lazy-load lifecycle for a pane section.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // Failed is set by the runtime's error path (WIP surfacing)
pub enum Loadable<T> {
    #[default]
    NotLoaded,
    Loading,
    Loaded(T),
    Failed(String),
}

/// Authoritative playback snapshot, owned by the reducer.
#[derive(Clone, Debug, Default)]
pub struct Playback {
    pub track: Option<Track>,
    pub is_playing: bool,
    pub progress: Duration,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// 0..=100
    pub volume: u8,
}
