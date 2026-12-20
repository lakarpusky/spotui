//! Actions (everything that can change state) and Effects (I/O the runtime
//! performs). The reducer maps Action -> Effects; it never does I/O itself.

use super::model::{Album, Artist, Cover, Playlist, SearchCategory, Track, Uri};
use super::ports::{Page, SearchPage};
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
    /// (albums, singles); `None` when it couldn't be fetched (logged, not shown).
    LoadedArtistDiscography { uri: Uri, counts: Option<(u32, u32)> },
    /// `None` when the stats couldn't be fetched (logged, not shown).
    LoadedPlaylistStats { uri: Uri, stats: Option<(u32, std::time::Duration)> },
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

#[derive(Debug)]
#[allow(dead_code)] // AddToPlaylist is reached via the `:` command palette (WIP)
pub enum Effect {
    FetchPlaylists { offset: u32 },
    /// Followed artists page by cursor: the last loaded artist's uri.
    FetchArtists { after: Option<Uri> },
    FetchAlbums { offset: u32 },
    FetchTracks { context: Uri, offset: u32 },
    FetchPlaylistStats { uri: Uri },
    FetchArtistDiscography { uri: Uri },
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
