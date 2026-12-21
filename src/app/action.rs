//! Actions (everything that can change state) and Effects (I/O the runtime
//! performs). The reducer maps Action -> Effects; it never does I/O itself.

use super::model::{Album, Artist, Cover, Playlist, ReleaseGroup, SearchCategory, Track, Uri};
use super::ports::{LengthPage, Page, SearchPage};
use super::state::Pane;

#[derive(Debug)]
pub enum Action {
    FocusPane(Pane),
    SetLibraryMode(crate::app::state::LibraryMode),
    CyclePane,
    MoveSelection(i32),
    ActivateSelection,
    ResizePane(i32),

    TogglePlay,
    Next,
    Previous,
    SeekBy(i64),
    VolumeBy(i8),
    ToggleShuffle,
    CycleRepeat,

    OpenSearch,
    SearchInput(char),
    SearchBackspace,
    SearchCategory(SearchCategory),
    CloseSearch,

    OpenCommand,
    CommandInput(char),
    CommandBackspace,
    SubmitCommand,
    CloseOverlay,

    LoadedPlaylists(Page<Playlist>),
    LoadedArtists(Page<Artist>),
    LoadedAlbums(Page<Album>),
    LoadedTracks(Uri, Page<Track>),
    /// Background results: `None` when the call failed (logged, not shown).
    LoadedPlaylistLengths { uri: Uri, offset: u32, page: Option<LengthPage> },
    LoadedReleaseCount { uri: Uri, group: ReleaseGroup, count: Option<u32> },
    LoadedCover(Uri, Cover),
    LoadedSearch { query: String, cat: SearchCategory, offset: u32, page: SearchPage },
    /// The librespot player finished the current track → advance.
    /// (Constructed only by the live player's event stream.)
    #[allow(dead_code)]
    TrackEnded,
    /// librespot reported the track is unavailable / failed to load.
    PlaybackFailed(String),
    /// The OS output volume was read or changed outside spotui (0..=100).
    /// (Constructed only by the live system-volume watcher.)
    #[allow(dead_code)]
    VolumeSynced(u8),
    Tick,
    PortFailed(String),

    Quit,
}

impl Effect {
    /// Fetches for nice-to-have info the user didn't ask for. The runtime
    /// lets them through only when the app is idle, so they never delay
    /// what the user is doing or push it into Spotify's rate limit.
    pub fn is_background(&self) -> bool {
        matches!(self, Self::FetchPlaylistLengths { .. } | Self::FetchReleaseCount { .. })
    }
}

#[derive(Debug)]
#[allow(dead_code)] // AddToPlaylist is reached via the `:` command palette (WIP)
pub enum Effect {
    FetchPlaylists { offset: u32 },
    /// Followed artists page by cursor: the last loaded artist's uri.
    FetchArtists { after: Option<Uri> },
    FetchAlbums { offset: u32 },
    FetchTracks { context: Uri, offset: u32 },
    /// Background work (see `is_background`).
    FetchPlaylistLengths { uri: Uri, offset: u32 },
    FetchReleaseCount { uri: Uri, group: ReleaseGroup },
    FetchCover { url: Uri },
    Search { query: String, cat: SearchCategory, offset: u32 },
    CreatePlaylist { name: String },
    AddToPlaylist { playlist: Uri, track: Uri },

    Play { context: Uri, track: Uri },
    Pause,
    Resume,
    Seek { position_ms: u32 },
    SetVolume(u8),
}
