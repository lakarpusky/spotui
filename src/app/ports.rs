//! Ports — the only way the core touches the outside world.
//!
//! The reducer never calls these; it emits `Effect`s. The runtime holds the
//! adapters and executes effects off the render path, feeding results back as
//! `Action`s. The live build wires these to rspotify + librespot; nothing in
//! `app/` knows that.

use async_trait::async_trait;

use super::model::{Album, Artist, Cover, Playlist, SearchCategory, Track, Uri};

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
    #[error("{0}")]
    Other(String),
}

pub type PortResult<T> = Result<T, PortError>;

#[derive(Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    #[allow(dead_code)] // set by adapters for symmetry; consumers page by len
    pub offset: u32,
    pub total: u32,
}

/// Read side: metadata, library, and current playback — the Web API.
#[async_trait]
pub trait SpotifyApi: Send + Sync {
    async fn playlists(&self, offset: u32, limit: u32) -> PortResult<Page<Playlist>>;
    async fn artists(&self, offset: u32, limit: u32) -> PortResult<Page<Artist>>;
    async fn albums(&self, offset: u32, limit: u32) -> PortResult<Page<Album>>;
    async fn tracks(&self, context: &Uri, offset: u32, limit: u32) -> PortResult<Page<Track>>;
    async fn search(&self, query: &str, cat: SearchCategory) -> PortResult<super::model::SearchResults>;
    async fn create_playlist(&self, name: &str) -> PortResult<Playlist>;
    async fn add_to_playlist(&self, playlist: &Uri, track: &Uri) -> PortResult<()>;
    /// Decode an album-art thumbnail from its URL.
    async fn cover(&self, url: &Uri) -> PortResult<Cover>;
}

/// Write side: playback control, targeting our librespot Connect device.
#[async_trait]
pub trait Player: Send + Sync {
    /// Start playback of `track` within `context`. For the contextless Liked
    /// Songs list the reducer queues one track ahead to keep it advancing.
    async fn play(&self, context: &Uri, track: &Uri) -> PortResult<()>;
    async fn pause(&self) -> PortResult<()>;
    async fn resume(&self) -> PortResult<()>;
    async fn next(&self) -> PortResult<()>;
    async fn previous(&self) -> PortResult<()>;
    async fn seek(&self, position_ms: u32) -> PortResult<()>;
    async fn set_volume(&self, volume: u8) -> PortResult<()>;
    async fn set_shuffle(&self, on: bool) -> PortResult<()>;
    async fn set_repeat(&self, repeat: super::model::RepeatMode) -> PortResult<()>;
    async fn enqueue(&self, track: &Uri) -> PortResult<()>;
}
