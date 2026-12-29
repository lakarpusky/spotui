//! The only way the core touches the outside world. The reducer never calls these;
//! it emits `Effect`s, which the runtime runs.

use async_trait::async_trait;

use super::model::{Album, Artist, Cover, Playlist, Release, ReleaseKind, SearchCategory, SearchResults, Track, Uri};

#[derive(Debug, thiserror::Error)]
pub enum PortError {
    #[error("Spotify login expired; press R to log in again")]
    Unauthorized,
    #[error("Spotify no longer accepts your Client ID. Quit spotui and start it again.")]
    ClientRefused,
    #[error("network: {0}")]
    Network(String),
    /// A short rate limit, worth retrying; `retry_after` in seconds when Spotify
    /// says. A used-up quota isn't one: that comes as `Http`.
    #[error("rate limited")]
    RateLimited { retry_after: Option<u64> },
    /// A non-success Web API response; displays Spotify's own message only.
    #[error("{message}")]
    Http { status: u16, message: String },
    #[error("unreadable reply: {0}")]
    Unreadable(String),
    /// Already a sentence for the user.
    #[error("{0}")]
    Other(String),
}

impl PortError {
    /// What to tell the user when `doing` failed. `Other`, a usage block and an
    /// expired login say it all by themselves.
    pub fn explain(&self, doing: &str) -> String {
        let why = match self {
            Self::Other(said) | Self::Http { status: 429, message: said } => return said.clone(),
            Self::Unauthorized | Self::ClientRefused => return self.to_string(),
            Self::RateLimited { .. } => "Spotify is limiting how often spotui can call it.".into(),
            Self::Network(_) => "can't reach Spotify. Check your internet connection.".into(),
            Self::Unreadable(_) => "Spotify sent a reply spotui couldn't read.".into(),
            Self::Http { status: status @ 500.., .. } => format!("Spotify had a server error ({status}). Try again."),
            Self::Http { status, message } => format!("Spotify said \"{message}\" ({status})."),
        };
        format!("Couldn't {doing}: {why}")
    }

    /// What to say while the same call is tried again, after a server error or a
    /// rate limit.
    pub fn retrying(&self, doing: &str, attempt: usize, of: usize) -> String {
        let why = match self {
            Self::Http { status, .. } => format!("Spotify had a server error ({status})"),
            _ => "Spotify is limiting how often spotui can call it".into(),
        };
        format!("Couldn't {doing} yet: {why}. Trying again ({attempt} of {of})…")
    }
}

pub type PortResult<T> = Result<T, PortError>;

#[derive(Clone, Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub offset: u32,
    /// Spotify's own count, `skipped` rows included.
    pub total: u32,
    /// Rows left out: songs no longer available, and rows that couldn't be read.
    /// They still count for paging.
    pub skipped: u32,
}

/// Beyond this many songs a list's length isn't worth its calls.
pub const LENGTH_MAX_TRACKS: u32 = 2000;

/// One page of a playlist's track lengths: how many tracks the page covered,
/// their summed length, and the playlist's track count.
#[derive(Debug)]
pub struct LengthPage {
    pub total: u32,
    pub fetched: u32,
    pub length: std::time::Duration,
}

/// Liked Songs as read after it changed elsewhere: its row, its first page, and
/// its whole length when what's kept of it still adds up.
#[derive(Debug)]
pub struct LikedNow {
    pub row: Playlist,
    pub page: Page<Track>,
    pub length: Option<std::time::Duration>,
}

#[derive(Debug)]
pub struct SearchPage {
    pub results: SearchResults,
    pub total: u32,
}

/// Items per page of a list (playlists, artists, albums, tracks); the stored
/// pages are keyed by it.
pub const PAGE: u32 = 50;

/// The Web API: reads and library changes. And album art.
#[async_trait]
pub trait SpotifyApi: Send + Sync {
    /// The whole list at once; `again` reads it from Spotify whatever is stored.
    async fn playlists(&self, offset: u32, limit: u32, again: bool) -> PortResult<Page<Playlist>>;
    /// One playlist (or Liked Songs) as Spotify has it now; `None` when it isn't in the library.
    async fn playlist_now(&self, uri: &Uri) -> PortResult<Option<Playlist>>;
    /// Liked Songs now that `changed` were liked or unliked elsewhere. One call.
    async fn liked_now(&self, changed: &[Uri]) -> PortResult<LikedNow>;
    /// Followed artists, after the artist `after` (cursor-paged by Spotify).
    async fn artists(&self, after: Option<&Uri>, limit: u32) -> PortResult<Page<Artist>>;
    async fn albums(&self, offset: u32, limit: u32) -> PortResult<Page<Album>>;
    async fn tracks(&self, context: &Uri, offset: u32, limit: u32) -> PortResult<Page<Track>>;
    /// A list that changed, from `offset`: as many songs as one call can bring,
    /// none for what's stored already.
    async fn tracks_again(&self, context: &Uri, offset: u32) -> PortResult<Page<Track>>;
    async fn search(&self, query: &str, cat: SearchCategory, offset: u32) -> PortResult<SearchPage>;
    /// One page of an artist's releases, all groups (`None`) or one. One call.
    async fn artist_releases(&self, artist: &Uri, group: Option<ReleaseKind>, offset: u32)
        -> PortResult<Page<Release>>;
    /// The artist's release count, if their first release page is on disk
    /// and fresh. Never a call.
    async fn cached_release_total(&self, artist: &Uri) -> Option<u32>;
    /// The lengths of one page of a playlist's (or Liked Songs') tracks,
    /// from `offset`. One call.
    async fn playlist_lengths(&self, playlist: &Uri, offset: u32) -> PortResult<LengthPage>;
    async fn create_playlist(&self, name: &str) -> PortResult<Playlist>;
    /// Take a song out of a playlist the user owns. One call.
    async fn remove_from_playlist(&self, playlist: &Uri, track: &Uri) -> PortResult<()>;
    /// From the stored pages while the playlist is unchanged, else read live.
    async fn playlist_has(&self, playlist: &Uri, track: &Uri) -> PortResult<bool>;
    async fn add_to_playlist(&self, playlist: &Uri, track: &Uri) -> PortResult<()>;
    /// Like a song, save an album or follow an artist, by its uri. One call.
    async fn save_to_library(&self, uri: &Uri) -> PortResult<()>;
    /// `save_to_library` for a song, with what's known of it.
    async fn like(&self, track: &Track) -> PortResult<()> {
        self.save_to_library(&track.uri).await
    }
    /// Undo `save_to_library`. One call.
    async fn remove_from_library(&self, uri: &Uri) -> PortResult<()>;
    /// Whether the user saved this album (or liked, followed…). One call.
    async fn in_library(&self, uri: &Uri) -> PortResult<bool>;
    /// Log in again in the browser, after `Unauthorized`.
    async fn log_in(&self) -> PortResult<Relogin>;
    async fn cover(&self, url: &Uri) -> PortResult<Cover>;
}

/// How a browser login asked for while running ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relogin {
    /// A newer call took its place.
    CalledOff,
    SameAccount,
    /// What's loaded and the streaming login are someone else's.
    OtherAccount,
}

/// Playback control of the in-process player. Track order (next/previous,
/// shuffle, repeat) is owned by the reducer, so it isn't part of this port.
#[async_trait]
pub trait Player: Send + Sync {
    /// Load `track` at `position_ms`, playing unless `paused`. `context` is
    /// informational; the reducer picks every next track itself.
    async fn play(&self, context: &Uri, track: &Uri, position_ms: u32, paused: bool) -> PortResult<()>;
    /// Get `track` ready while another plays, so it starts with no gap.
    async fn preload(&self, track: &Uri) -> PortResult<()>;
    async fn pause(&self) -> PortResult<()>;
    async fn resume(&self) -> PortResult<()>;
    async fn seek(&self, position_ms: u32) -> PortResult<()>;
    async fn set_volume(&self, volume: u8) -> PortResult<()>;
    /// Replace the streaming connection with a fresh one, logging in again
    /// if Spotify rejected the saved login. Progress arrives as
    /// `Action::Connection`.
    async fn reconnect(&self) -> PortResult<()>;
}
