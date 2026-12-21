//! Ports — the only way the core touches the outside world.
//!
//! The reducer never calls these; it emits `Effect`s. The runtime holds the
//! adapters and executes effects off the render path, feeding results back as
//! `Action`s. The live build wires these to the Web API (reqwest) and an
//! in-process librespot player; nothing in `app/` knows that.

use async_trait::async_trait;

use super::model::{Album, Artist, Cover, Playlist, ReleaseGroup, SearchCategory, Track, Uri};

#[derive(Debug, thiserror::Error)]
#[allow(dead_code)] // some variants are only constructed by the live adapters
pub enum PortError {
    #[error("auth expired")]
    Unauthorized,
    #[error("premium required")]
    PremiumRequired,
    #[error("no active device")]
    NoDevice,
    #[error("network: {0}")]
    Network(String),
    /// A non-success Web API response; displays Spotify's own message only.
    #[error("{message}")]
    Http { status: u16, message: String },
    #[error("{0}")]
    Other(String),
}

pub type PortResult<T> = Result<T, PortError>;

#[derive(Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub offset: u32,
    pub total: u32,
}

/// One page of a playlist's track lengths: how many tracks the page covered,
/// their summed length, and the playlist's track count.
#[derive(Debug)]
pub struct LengthPage {
    pub total: u32,
    pub fetched: u32,
    pub length: std::time::Duration,
}

/// One page of search results, plus how many the search has in total.
#[derive(Debug)]
pub struct SearchPage {
    pub results: super::model::SearchResults,
    pub total: u32,
}

/// Read side: metadata, library, and current playback — the Web API.
#[async_trait]
pub trait SpotifyApi: Send + Sync {
    async fn playlists(&self, offset: u32, limit: u32) -> PortResult<Page<Playlist>>;
    /// Followed artists, after the artist `after` (cursor-paged by Spotify).
    async fn artists(&self, after: Option<&Uri>, limit: u32) -> PortResult<Page<Artist>>;
    async fn albums(&self, offset: u32, limit: u32) -> PortResult<Page<Album>>;
    async fn tracks(&self, context: &Uri, offset: u32, limit: u32) -> PortResult<Page<Track>>;
    async fn search(&self, query: &str, cat: SearchCategory, offset: u32) -> PortResult<SearchPage>;
    /// How many releases of one kind an artist has. One call.
    async fn release_count(&self, artist: &Uri, group: ReleaseGroup) -> PortResult<u32>;
    /// The lengths of one page of a playlist's (or Liked Songs') tracks,
    /// from `offset`. One call.
    async fn playlist_lengths(&self, playlist: &Uri, offset: u32) -> PortResult<LengthPage>;
    async fn create_playlist(&self, name: &str) -> PortResult<Playlist>;
    async fn add_to_playlist(&self, playlist: &Uri, track: &Uri) -> PortResult<()>;
    /// Decode an album-art thumbnail from its URL.
    async fn cover(&self, url: &Uri) -> PortResult<Cover>;
}

/// Playback control of the in-process player. Track order (next/previous,
/// shuffle, repeat) is owned by the reducer, so it isn't part of this port.
#[async_trait]
pub trait Player: Send + Sync {
    /// Start playback of `track`. `context` is informational; the reducer
    /// picks every next track itself.
    async fn play(&self, context: &Uri, track: &Uri) -> PortResult<()>;
    async fn pause(&self) -> PortResult<()>;
    async fn resume(&self) -> PortResult<()>;
    async fn seek(&self, position_ms: u32) -> PortResult<()>;
    async fn set_volume(&self, volume: u8) -> PortResult<()>;
}
