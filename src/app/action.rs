//! Actions (everything that can change state) and Effects (I/O the runtime
//! performs). The reducer maps Action -> Effects; it never does I/O itself.

use std::time::Duration;

use super::lookup::{Listed, Lookup};
use super::model::{Album, Artist, Connection, Cover, Playlist, Release, ReleaseKind, SearchCategory, Track, Uri};
use super::ports::{LengthPage, LikedNow, Page, SearchPage};
use super::state::{LibraryMode, Pane};

#[derive(Debug)]
pub enum Action {
    FocusPane(Pane),
    SetLibraryMode(LibraryMode),
    CyclePane,
    MoveSelection(i32),
    /// Left/right between cards on the artist page.
    MoveAcross(i32),
    /// Cards per row on the artist page, reported after each draw.
    ArtistColumns(u16),
    /// What the window as last drawn has room for: the library pane's widest,
    /// and whether only the focused pane shows.
    Layout {
        library_max: u16,
        one_pane: bool,
    },
    ActivateSelection,
    /// Ctrl+Enter: play the selected album on an artist page without opening
    /// it. Elsewhere the same as Enter.
    PlaySelection,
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
    /// How long the app waited for the next key of a `:` command. Pasted and
    /// scripted keys come milliseconds apart; typed ones can't.
    KeyAfter(Duration),
    CommandInput(char),
    CommandBackspace,
    SubmitCommand,
    CloseOverlay,
    ToggleKeys,

    LoadedPlaylists(Page<Playlist>),
    /// `:refresh`: the playlists as they are now.
    Rechecked(Page<Playlist>),
    /// The same for the one on screen; `None` when it's gone.
    RecheckedList(Uri, Option<Playlist>),
    /// A page of a list that changed.
    UpdatedTracks(Uri, Page<Track>),
    LoadedArtists(Page<Artist>),
    LoadedAlbums(Page<Album>),
    LoadedTracks(Uri, Page<Track>),
    /// A page of the artist's (first field) releases.
    /// `None`: every group.
    LoadedReleases(Uri, Option<ReleaseKind>, Page<Release>),
    /// Release counts already on disk, per artist: fills library rows.
    PeekedReleases(Vec<(Uri, u32)>),
    /// Esc: back to the artist page the current list was opened from.
    Back,
    /// g: show the list that's playing, cursor on the current song.
    GoToPlaying,
    /// Background results: `None` when the call failed (logged, not shown).
    LoadedPlaylistLengths {
        uri: Uri,
        offset: u32,
        page: Option<LengthPage>,
    },
    /// `None` when it couldn't be fetched (logged, not shown).
    LoadedCover(Uri, Option<Cover>),
    LoadedSearch {
        query: String,
        cat: SearchCategory,
        offset: u32,
        page: SearchPage,
    },
    TrackEnded(Uri),
    /// librespot couldn't play or preload this track, and why.
    PlaybackFailed(Uri, String),
    /// The same, because Spotify doesn't have it here: trying again can't help.
    Unavailable(Uri),
    /// The player started, resumed or paused this track, or fell behind: where it is.
    PlayerAt(Uri, Duration),
    PreloadNext,
    /// The login kept from last time was refused before anything was answered.
    SavedLoginRefused {
        client: bool,
    },
    /// The first connection failed: the app ends, saying why.
    StartFailed(String),
    Connection(Connection),
    /// R: replace the streaming connection with a fresh one, and log in again
    /// if the Web API login was refused.
    Reconnect,
    /// Spotify refused the Web API login.
    LoginExpired,
    ClientRefused,
    LoggedIn,
    Tick,
    /// The effect that failed, and why.
    PortFailed(Effect, String),
    /// A call is being tried again, and what to say; `None` once it's over. The
    /// number tells the calls apart.
    Retrying(u64, Option<String>),
    /// `:new` went through.
    CreatedPlaylist(Playlist),
    Edited(Edit),
    /// `:add` found the song in the playlist, so nothing was sent.
    AlreadyAdded(Edit),
    /// The list `:remove <kind>:<name>` looks in, read whole.
    ReadAdded(Lookup, Listed),
    /// Whether an album is saved or an artist followed; `None` when the check
    /// failed (logged).
    CheckedSaved(Uri, Option<bool>),
    /// Spotify pushed that these songs were liked or unliked.
    LikedElsewhere(Vec<Uri>),
    LikedNow(Box<LikedNow>),

    Quit,
    /// The system or a closed window asks to quit.
    Terminate,
}

impl Effect {
    /// Fetches for nice-to-have info the user didn't ask for. The runtime
    /// lets them through only when the app is idle, so they never delay
    /// what the user is doing or push it into Spotify's rate limit.
    pub fn is_background(&self) -> bool {
        matches!(self, Self::FetchPlaylistLengths { .. } | Self::UpdateTracks { .. } | Self::ReadLiked { .. })
    }

    /// For "Couldn't …" when it fails.
    pub fn doing(&self) -> &'static str {
        match self {
            Self::FetchPlaylists { .. } => "load your playlists",
            Self::RecheckPlaylists | Self::RecheckList { .. } => "check for changes",
            Self::FetchArtists { .. } => "load your artists",
            Self::FetchAlbums { .. } => "load your albums",
            Self::FetchTracks { .. } | Self::UpdateTracks { .. } | Self::ReadLiked { .. } => "load the songs",
            Self::FetchReleases { .. } => "load the releases",
            Self::Search { .. } => "search",
            Self::CreatePlaylist { .. } => "create the playlist",
            Self::ReadAdded(_) | Self::CheckSaved { .. } => "check your library",
            Self::Edit(edit) => edit.doing(),
            Self::Reconnect => "reconnect",
            Self::Login => "log in to Spotify",
            Self::Play { .. }
            | Self::Preload { .. }
            | Self::Pause
            | Self::Resume
            | Self::Seek { .. }
            | Self::SetVolume(_) => "play the song",
            // Their failures are never shown.
            Self::PeekReleases { .. } | Self::FetchPlaylistLengths { .. } | Self::FetchCover { .. } => "load that",
        }
    }

    /// Commands to the player, which have to reach it in order. Not
    /// `Reconnect`: that one can take minutes.
    pub fn is_control(&self) -> bool {
        use Effect::*;
        matches!(self, Play { .. } | Preload { .. } | Pause | Resume | Seek { .. } | SetVolume(_))
    }
}

/// A change to the user's library, one call each. It carries the item so the
/// lists in memory can follow without a refetch.
#[derive(Clone, Debug)]
pub enum Edit {
    Like(Track),
    Unlike(Track),
    Save(Album),
    Unsave(Album),
    Follow(Artist),
    Unfollow(Artist),
    /// A playlist out of the library; for one the user owns, that deletes it.
    Remove(Playlist),
    /// A song at the end of a playlist.
    Add {
        playlist: Playlist,
        track: Track,
    },
    /// A song out of a playlist the user owns, every copy of it.
    TakeOut {
        playlist: Playlist,
        track: Track,
    },
}

impl Edit {
    fn doing(&self) -> &'static str {
        match self {
            Self::Like(_) => "like the song",
            Self::Unlike(_) => "remove the song from Liked Songs",
            Self::Save(_) => "save the album",
            Self::Unsave(_) => "remove the album",
            Self::Follow(_) => "follow the artist",
            Self::Unfollow(_) => "unfollow the artist",
            Self::Remove(_) => "remove the playlist",
            Self::Add { .. } => "add the song to the playlist",
            Self::TakeOut { .. } => "remove the song from the playlist",
        }
    }

    pub fn uri(&self) -> &str {
        match self {
            Self::Like(t) | Self::Unlike(t) | Self::Add { track: t, .. } | Self::TakeOut { track: t, .. } => &t.uri,
            Self::Remove(p) => &p.uri,
            Self::Save(a) | Self::Unsave(a) => &a.uri,
            Self::Follow(a) | Self::Unfollow(a) => &a.uri,
        }
    }
}

#[derive(Debug)]
pub enum Effect {
    FetchPlaylists {
        offset: u32,
    },
    /// Read the playlists again, whatever is stored.
    RecheckPlaylists,
    /// Only this one, to see whether its songs changed.
    RecheckList {
        uri: Uri,
    },
    /// A page of a list that changed. Background work.
    UpdateTracks {
        context: Uri,
        offset: u32,
    },
    /// The top of Liked Songs, `songs` having changed elsewhere. Background work.
    ReadLiked {
        songs: Vec<Uri>,
    },
    /// Followed artists page by cursor: the last loaded artist's uri.
    FetchArtists {
        after: Option<Uri>,
    },
    FetchAlbums {
        offset: u32,
    },
    FetchTracks {
        context: Uri,
        offset: u32,
    },
    FetchReleases {
        uri: Uri,
        group: Option<ReleaseKind>,
        offset: u32,
    },
    /// Read these artists' release counts from the disk cache only; never HTTP.
    PeekReleases {
        uris: Vec<Uri>,
    },
    FetchPlaylistLengths {
        uri: Uri,
        offset: u32,
    },
    FetchCover {
        url: Uri,
    },
    Search {
        query: String,
        cat: SearchCategory,
        offset: u32,
    },
    CreatePlaylist {
        name: String,
    },
    Edit(Edit),
    /// Read a whole list of added things to look through: disk first, then
    /// Spotify.
    ReadAdded(Lookup),
    /// Ask Spotify whether this album is saved or artist followed, for its ✓.
    CheckSaved {
        uri: Uri,
    },

    /// Load `track` at `position_ms`; `paused` loads it without playing.
    Play {
        context: Uri,
        track: Uri,
        position_ms: u32,
        paused: bool,
    },
    Preload {
        track: Uri,
    },
    Reconnect,
    /// The Web API login again, in the browser.
    Login,
    Pause,
    Resume,
    Seek {
        position_ms: u32,
    },
    SetVolume(u8),
}
