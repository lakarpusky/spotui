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

/// The section a release is listed under (Spotify's `album_type`). Singles
/// include EPs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleaseKind {
    Album,
    Single,
    Compilation,
}

impl ReleaseKind {
    /// Section order on an artist page.
    pub const ORDER: [ReleaseKind; 3] = [Self::Album, Self::Single, Self::Compilation];
}

impl Release {
    /// Spotify files EPs as singles; by its own rule one of 4 or more tracks
    /// is an EP.
    pub fn is_ep(&self) -> bool {
        self.kind == ReleaseKind::Single && self.track_count >= 4
    }
}

/// What an artist page shows (`:albums`, `:singles`, `:eps`, `:compilations`,
/// `:all`). Each filter but `All` reads its own group from Spotify; singles
/// and EPs share the singles group and split it by `Release::is_ep`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReleaseFilter {
    #[default]
    All,
    Albums,
    Singles,
    Eps,
    Compilations,
}

impl ReleaseFilter {
    /// The command word for a filter, as typed after `:`.
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "all" => Self::All,
            "album" | "albums" => Self::Albums,
            "single" | "singles" => Self::Singles,
            "ep" | "eps" => Self::Eps,
            "comp" | "compilation" | "compilations" => Self::Compilations,
            _ => return None,
        })
    }

    /// The Spotify group it reads (`include_groups`); `None` reads them all.
    pub fn group(self) -> Option<ReleaseKind> {
        match self {
            Self::All => None,
            Self::Albums => Some(ReleaseKind::Album),
            Self::Singles | Self::Eps => Some(ReleaseKind::Single),
            Self::Compilations => Some(ReleaseKind::Compilation),
        }
    }

    pub fn keeps(self, r: &Release) -> bool {
        let kind = self.group().is_none_or(|k| r.kind == k);
        kind && match self {
            Self::Singles => !r.is_ep(),
            Self::Eps => r.is_ep(),
            _ => true,
        }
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
#[allow(dead_code)] // Failed is set by the runtime's error path (WIP surfacing)
pub enum Loadable<T> {
    #[default]
    NotLoaded,
    Loading,
    Loaded(T),
    Failed(String),
}

/// The streaming connection to Spotify, as the player reports it.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(dead_code)] // only the live player reports a lost connection
pub enum Connection {
    #[default]
    Online,
    /// It dropped; automatic attempts are running.
    Reconnecting,
    /// The attempts failed. Why, and what to do, for the user.
    Offline(String),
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
