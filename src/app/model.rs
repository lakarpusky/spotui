//! Domain entities. Pure data — no I/O, no framework types.

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub type Uri = String;

/// Sentinel context for the user's saved tracks ("Liked Songs"), which isn't a
/// real playlist in the API.
pub const LIKED_URI: &str = "spotui:liked";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub uri: Uri,
    pub title: String,
    pub artists: Vec<String>,
    pub artist_uri: Option<Uri>,
    pub album: String,
    pub album_uri: Option<Uri>,
    pub duration: Duration,
    /// Album-art thumbnail URL, if the source carried one.
    pub cover_url: Option<Uri>,
    /// False when Spotify says it can't play here.
    pub playable: bool,
}

/// A decoded album-art thumbnail: a square RGB grid the UI renders as
/// half-blocks. Side length is small (source is downscaled on decode).
#[derive(Clone, Debug)]
pub struct Cover {
    pub side: u16,
    pub pixels: Vec<(u8, u8, u8)>,
    /// Read from disk, so no download to pace.
    pub from_disk: bool,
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
}

/// One of an artist's releases, as listed on their page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub uri: Uri,
    pub name: String,
    pub kind: ReleaseKind,
    pub year: Option<u16>,
    pub track_count: u32,
    pub cover_url: Option<String>,
}

/// Spotify's `album_type`. Singles include EPs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleaseKind {
    Album,
    Single,
    Compilation,
}

impl ReleaseKind {
    /// The order Spotify lists them in, and the page shows them.
    pub const ORDER: [ReleaseKind; 3] = [Self::Album, Self::Single, Self::Compilation];
}

impl Release {
    /// Holds the place of a row that couldn't be read, so counting the list
    /// still says where the next page starts. Never shown.
    pub fn unreadable(kind: ReleaseKind) -> Self {
        Self { uri: String::new(), name: String::new(), kind, year: None, track_count: 0, cover_url: None }
    }

    pub fn is_unreadable(&self) -> bool {
        self.uri.is_empty()
    }

    /// Spotify files EPs as singles; by its rule 4+ tracks is an EP.
    pub fn is_ep(&self) -> bool {
        self.kind == ReleaseKind::Single && self.track_count >= 4
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Album {
    pub uri: Uri,
    pub name: String,
    pub artist: String,
    pub cover_url: Option<Uri>,
    /// From the list itself (`total_tracks`); None if Spotify left it out.
    pub track_count: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playlist {
    pub uri: Uri,
    pub name: String,
    pub track_count: u32,
    /// The user's own, not one shared with them (collaborative).
    pub owned: bool,
    /// Another one means its songs changed since. None if Spotify left it out.
    pub version: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Append a further page, skipping anything already listed. Spotify's
    /// search pages overlap, and the same song or album often comes back under
    /// several ids (single vs album release, clean vs explicit), so songs and
    /// albums are matched by name and artist, artists by id.
    pub fn extend_unique(&mut self, more: SearchResults) {
        fn push_new<T>(list: &mut Vec<T>, more: Vec<T>, key: impl Fn(&T) -> String) {
            let mut seen: std::collections::HashSet<String> = list.iter().map(&key).collect();
            list.extend(more.into_iter().filter(|x| seen.insert(key(x))));
        }
        let pair = |a: &str, b: &str| format!("{}\u{1f}{}", a.to_lowercase(), b.to_lowercase());
        match (self, more) {
            (Self::Tracks(a), Self::Tracks(b)) => push_new(a, b, |t| pair(&t.title, &t.artist_line())),
            (Self::Albums(a), Self::Albums(b)) => push_new(a, b, |x| pair(&x.name, &x.artist)),
            (Self::Artists(a), Self::Artists(b)) => push_new(a, b, |x| x.uri.clone()),
            _ => {}
        }
    }

    /// The same results with repeats inside the page removed.
    pub fn deduped(self) -> Self {
        let mut out = match &self {
            Self::Tracks(_) => Self::Tracks(Vec::new()),
            Self::Artists(_) => Self::Artists(Vec::new()),
            Self::Albums(_) => Self::Albums(Vec::new()),
        };
        out.extend_unique(self);
        out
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
pub enum Loadable<T> {
    #[default]
    NotLoaded,
    Loading,
    Loaded(T),
    Failed,
}

/// The streaming connection to Spotify, as the player reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Connection {
    #[default]
    Online,
    /// It dropped; automatic attempts are running.
    Reconnecting,
    /// The browser is open for a new login.
    LoggingIn,
    /// The attempts failed. Why, and what to do, for the user.
    Offline(String),
    /// The player itself is gone; only a restart brings it back.
    NoSound,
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
