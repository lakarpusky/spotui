//! What the user asked for, by a key or a `:` command, and doing it.

use crate::app::action::{Added, Edit, Listed, Lookup};
use crate::app::app::{event, fail, quit, set_error, set_notice, WebLogin};
use crate::app::edits::{already_in, edit_icon, settled};
use crate::app::filter::{plain, Command, Named, ReleaseFilter, Sort, SortBy};
use crate::app::loading::{load_releases, read_to_sort, reload_list, request_more_tracks, rest_then_page};
use crate::app::model::LibraryMode;
use crate::app::model::{Album, Artist, Playlist, SearchCategory, Track, Uri, LIKED_URI};
use crate::app::nav::{Overlay, Pane, Screen, Typing};
use crate::app::open::{
    activate, back_to_list, close_settings, cursor, go_command, go_to_playing, move_library, move_selection,
    open_artist, open_settings, picked_song, play_artist_release,
};
use crate::app::playback::{connection_changed, skip, start_track};
use crate::app::player::Transport;
use crate::app::ports::Page;
use crate::app::search::{close_overlay, open_search, search_edit, set_category, type_query};
use crate::app::settings::{Row, ViewMode};
use crate::app::store::{step, Listing};
use crate::app::sync::{ask_recheck, check_saved};
use crate::app::{filter, model, sync, Action, App, Effect};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum Intent {
    FocusPane(Pane),
    SetLibraryMode(LibraryMode),
    CyclePane,
    MoveSelection(i32),
    /// Left/right between cards on the artist page, or a setting's values.
    MoveAcross(i32),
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
    CommandInput(char),
    CommandBackspace,
    SubmitCommand,
    CloseOverlay,
    ToggleKeys,

    /// Esc: back to the artist page the current list was opened from.
    Back,
    /// g: show the list that's playing, cursor on the current song.
    GoToPlaying,
    /// R: replace the streaming connection with a fresh one, and log in again
    /// if the Web API login was refused.
    Reconnect,
    Quit,

    // Only the `:` line makes these.
    Filter(filter::Command),
    New(String),
    Volume(u8),
    SetPlaying(bool),
    Logout,
    /// `confirmed`: the playlist a first Enter asked about.
    Remove {
        words: String,
        confirmed: Option<Uri>,
    },
    Add(String),
    Like,
    Save,
    Follow,
    Settings,
    Refresh,
    GoTo(GoTo),
    View(ViewMode),
    Column(Row),
    /// Column and direction; `None` is the usual order.
    Sort(Option<(SortBy, Option<bool>)>),
}

/// The page of the song under the cursor.
#[derive(Clone, Copy, Debug)]
pub enum GoTo {
    Artist,
    Album,
}

pub(in crate::app) fn perform(state: &mut App, intent: Intent) -> Vec<Effect> {
    use Intent::*;
    match intent {
        FocusPane(p) => {
            state.nav.focus = p;
            vec![]
        }
        SetLibraryMode(mode) => {
            state.nav.focus = Pane::Library;
            state.nav.lib_mode = mode;
            sync::library(&mut state.store, mode)
        }
        CyclePane => {
            state.nav.focus = state.nav.focus.next();
            vec![]
        }
        ResizePane(delta) => {
            // With one pane there's no edge to move.
            if state.nav.focus == Pane::Library && !state.nav.one_pane {
                state.resize_library(delta);
            }
            vec![]
        }
        MoveSelection(delta) => move_selection(state, delta),
        MoveAcross(delta) => {
            if state.nav.focus != Pane::Tracks {
                return vec![];
            }
            if let Screen::Settings { selected, .. } = &state.nav.screen {
                return change_setting(state, Row::ALL[*selected], delta);
            }
            let before = cursor(state);
            if let Screen::Artist(page) = &mut state.nav.screen {
                let shown = page.with(state.store.discography(&page.uri));
                let (n, wrap) = (shown.choices().len(), shown.fully_loaded());
                page.selected = step(page.selected, n, delta, wrap);
            }
            rest_then_page(state, before)
        }
        ActivateSelection => activate(state),
        PlaySelection => match (&state.nav.overlay, &state.nav.screen, state.nav.focus) {
            (Overlay::None, Screen::Artist(_), Pane::Tracks) => play_artist_release(state),
            _ => activate(state),
        },
        // No stream to drive: remember the choice for when it's back.
        TogglePlay if state.connection != model::Connection::Online => {
            state.player.resume_on_reconnect = !state.player.resume_on_reconnect;
            vec![]
        }
        TogglePlay if state.player.track.is_none() => vec![],
        TogglePlay if state.player.transport == Transport::Stopped => {
            let (ctx, t) = (state.player.context.clone(), state.player.track.clone());
            t.map(|t| start_track(state, ctx.unwrap_or_default(), t)).unwrap_or_default()
        }
        TogglePlay => {
            if state.player.is_playing() {
                // Freeze the bar at the real position, then stop extrapolating.
                state.player.progress = state.player.display_progress();
                state.player.transport.set_playing(false);
                state.player.last_sync = Instant::now();
                vec![Effect::Pause]
            } else {
                state.player.transport.set_playing(true);
                state.player.last_sync = Instant::now();
                vec![Effect::Resume]
            }
        }
        Next => skip(state, 1),
        Previous => skip(state, -1),
        SeekBy(secs) => {
            let Some(length) = state.player.track.as_ref().map(|t| t.duration) else { return vec![] };
            if state.player.transport.is_empty() {
                return vec![];
            }
            // We own playback state (no poll to correct it), so update locally.
            let to =
                Duration::from_secs(state.player.display_progress().as_secs().saturating_add_signed(secs)).min(length);
            state.player.progress = to;
            state.player.last_sync = Instant::now();
            vec![Effect::Seek { position_ms: to.as_millis() as u32 }]
        }
        VolumeBy(delta) => {
            let v = (state.player.volume as i16 + delta as i16).clamp(0, 100) as u8;
            state.player.volume = v;
            vec![Effect::SetVolume(v)]
        }
        ToggleShuffle => {
            state.player.shuffle = !state.player.shuffle;
            if state.player.shuffle {
                state.player.rebuild_shuffle();
            } else {
                state.player.shuffle_order.clear();
                state.player.shuffle_cursor = 0;
            }
            state.player.upcoming = state.player.next_songs(10);
            vec![]
        }
        CycleRepeat => {
            state.player.repeat = state.player.repeat.cycle();
            state.player.upcoming = state.player.next_songs(10);
            vec![]
        }
        OpenSearch => open_search(state),
        SearchInput(c) => type_query(state, c),
        SearchBackspace => search_edit(state, |q| {
            q.pop();
        }),
        Intent::SearchCategory(cat) => set_category(state, cat),
        CloseSearch | CloseOverlay => close_overlay(state),
        OpenCommand => {
            state.nav.overlay = Overlay::Command { input: String::new() };
            state.nav.typing = Typing::default();
            state.nav.confirm = None;
            vec![]
        }
        ToggleKeys => {
            state.nav.keys_open = !state.nav.keys_open;
            vec![]
        }
        CommandInput(c) => {
            if let Overlay::Command { input } = &mut state.nav.overlay {
                input.push(c);
                state.nav.confirm = None;
            }
            vec![]
        }
        CommandBackspace => {
            if let Overlay::Command { input } = &mut state.nav.overlay {
                input.pop();
                state.nav.confirm = None;
            }
            vec![]
        }
        SubmitCommand => submit(state),
        GoToPlaying => go_to_playing(state),
        Back if matches!(state.nav.screen, Screen::Settings { .. }) => close_settings(state),
        Back => match state.nav.back.pop() {
            Some(uri) if !uri.starts_with("spotify:artist:") => back_to_list(state, uri),
            Some(uri) => {
                let left = state.nav.list().map(Uri::from);
                let fx = open_artist(state, uri, true);
                // On the card just left, which after `g` isn't the last one opened.
                if let (Screen::Artist(page), Some(left)) = (&mut state.nav.screen, left) {
                    page.select(state.store.discography(&page.uri), &left);
                }
                fx
            }
            None => vec![],
        },
        Reconnect if !state.needs_reconnect() => vec![],
        Reconnect => reconnect(state),
        Quit => quit(state),
        Filter(cmd) => apply(state, cmd),
        New(name) => send_change(state, Effect::CreatePlaylist { name }),
        Volume(v) => {
            state.player.volume = v.min(100);
            vec![Effect::SetVolume(state.player.volume)]
        }
        SetPlaying(play) => {
            // Offline, the choice waits in `resume_on_reconnect`.
            let online = state.connection == model::Connection::Online;
            let playing = if online { state.player.is_playing() } else { state.player.resume_on_reconnect };
            if playing == play {
                vec![]
            } else {
                perform(state, TogglePlay)
            }
        }
        Logout => {
            state.logout = true;
            quit(state)
        }
        Remove { words, confirmed } => remove_command(state, &words, confirmed),
        Add(name) => add_command(state, &name),
        Like => library_command(state, "like"),
        Save => library_command(state, "save"),
        Follow => library_command(state, "follow"),
        Settings => open_settings(state),
        Refresh => refresh_command(state),
        GoTo(page) => go_command(state, page),
        View(view) => set_view(state, view),
        Column(row) => toggle_column(state, row),
        Sort(words) => sort_view(state, words),
    }
}

fn reconnect(state: &mut App) -> Vec<Effect> {
    if let Some(left) = state.reconnect_wait() {
        return fail(state, &format!("You can reconnect again in {}s.", left.as_secs() + 1));
    }
    state.reconnected_at = Some(Instant::now());
    let mut fx = vec![];
    if state.stream_needs_reconnect() {
        // At once, so pressing it again can't start another.
        connection_changed(state, model::Connection::Reconnecting);
        fx.push(Effect::Reconnect);
    }
    if state.login_needs_reconnect() {
        state.web_login = WebLogin::InBrowser;
        // What it said about the old login would hide where to go.
        state.last_error = None;
        fx.push(Effect::Login);
    }
    fx
}

/// Enter on the `:` line.
pub(in crate::app) fn submit(state: &mut App) -> Vec<Effect> {
    let Overlay::Command { input } = &state.nav.overlay else {
        return vec![];
    };
    let line = input.trim().to_string();
    state.nav.overlay = Overlay::None;
    let confirmed = state.nav.confirm.take().map(|(uri, _)| uri);
    let Some(first) = line.split_whitespace().next() else {
        return vec![];
    };
    // A change is judged before its words: refused, it says why whatever its form.
    if CHANGES.contains(&first) {
        if let Some(why) = change_refused(state) {
            return fail(state, why);
        }
    }
    let fx = match parse(&line, confirmed) {
        Ok(intent) => perform(state, intent),
        Err(usage) => fail(state, &usage),
    };
    if state.nav.confirm.is_some() {
        // Enter is judged alone, so confirming a pasted name works.
        state.nav.typing = Typing::default();
        state.nav.overlay = Overlay::Command { input: line };
    }
    fx
}

/// `line` is trimmed and not empty. `Err`: its usage.
fn parse(line: &str, confirmed: Option<Uri>) -> Result<Intent, String> {
    if let Some(cmd) = filter::parse(line) {
        return cmd.map(Intent::Filter);
    }
    let mut words = line.split_whitespace();
    let cmd = words.next().unwrap_or_default();
    let rest: Vec<&str> = words.collect();
    let alone = |intent| match rest.is_empty() {
        true => Ok(intent),
        false => Err(format!("Usage: :{cmd} (no arguments)")),
    };
    match cmd {
        "new" if rest.is_empty() => Err("Usage: :new <playlist name>".into()),
        "new" => Ok(Intent::New(rest.join(" "))),
        "vol" | "volume" => {
            rest.first().and_then(|v| v.parse().ok()).map(Intent::Volume).ok_or_else(|| "Usage: :vol <0-100>".into())
        }
        "play" => Ok(Intent::SetPlaying(true)),
        "pause" => Ok(Intent::SetPlaying(false)),
        "shuffle" => Ok(Intent::ToggleShuffle),
        "repeat" => Ok(Intent::CycleRepeat),
        "quit" | "q" => Ok(Intent::Quit),
        "logout" => alone(Intent::Logout),
        "remove" => Ok(Intent::Remove { words: rest.join(" "), confirmed }),
        "settings" => alone(Intent::Settings),
        "refresh" => alone(Intent::Refresh),
        "add" => Ok(Intent::Add(rest.join(" "))),
        "like" => alone(Intent::Like),
        "save" => alone(Intent::Save),
        "follow" => alone(Intent::Follow),
        _ if cmd == "go" || cmd.starts_with("go:") => match line.strip_prefix("go:") {
            Some("artist") => Ok(Intent::GoTo(GoTo::Artist)),
            Some("album") => Ok(Intent::GoTo(GoTo::Album)),
            _ => Err("Usage: :go:artist or :go:album".into()),
        },
        _ if cmd == "view" || cmd.starts_with("view:") => match line.strip_prefix("view:") {
            Some("grid") => Ok(Intent::View(ViewMode::Grid)),
            Some("list") => Ok(Intent::View(ViewMode::List)),
            Some("compact") => Ok(Intent::View(ViewMode::Compact)),
            _ => Err("Usage: :view:list, :view:grid or :view:compact".into()),
        },
        _ if cmd == "col" || cmd.starts_with("col:") => match line.strip_prefix("col:") {
            Some("album") => Ok(Intent::Column(Row::AlbumColumn)),
            Some("time") => Ok(Intent::Column(Row::TimeColumn)),
            _ => Err("Usage: :col:album or :col:time".into()),
        },
        _ if cmd == "sort" || cmd.starts_with("sort:") => match line.strip_prefix("sort:").and_then(Sort::words) {
            None if line != "sort" => {
                Err("Usage: :sort:title, :sort:album, :sort:artist, :sort:time or :sort:year (:asc or :desc), or :sort"
                    .into())
            }
            words => Ok(Intent::Sort(words)),
        },
        _ => Err(format!("Unknown command: :{line}")),
    }
}

/// `:like` `:save` `:follow`: one call, none when the lists here already show
/// it's done.
pub(in crate::app) fn library_command(state: &mut App, cmd: &str) -> Vec<Effect> {
    let edit = match cmd {
        "like" => song_target(state).map(Edit::Like).ok_or("Pick a song, or play one."),
        "save" => album_target(state).map(Edit::Save).ok_or("Open an album, or pick one on an artist page."),
        _ => open_artist_page(state).map(Edit::Follow).ok_or("Open an artist page to follow."),
    };
    match edit {
        // Liked already, further down the list than what's loaded? Liking it again would miscount.
        Ok(Edit::Like(t)) if t.uri.starts_with("spotify:track:") && state.store.liked_says(&t.uri).is_none() => {
            check_first(state, Edit::Like(t))
        }
        Ok(edit) => send_edit(state, edit),
        Err(msg) => fail(state, msg),
    }
}

/// `:remove` alone takes what's under the cursor in the active panel, or the
/// album that's open;
/// `album:<name>` and the like what has that name, wherever the cursor is; any
/// other words are the full name of a playlist. Only what the user added can go.
pub(in crate::app) fn remove_command(state: &mut App, words: &str, confirmed: Option<Uri>) -> Vec<Effect> {
    let target = match parse_removal(words) {
        Some(Err(usage)) => Err(usage.into()),
        Some(Ok(Request::Album(name))) => return look_up(state, Added::Albums, name),
        Some(Ok(Request::Artist(name))) => return look_up(state, Added::Artists, name),
        Some(Ok(Request::Song { name, list })) => match song_list(state, list) {
            Ok(list) => return look_up(state, Added::Songs(list), name),
            Err(msg) => Err(msg),
        },
        None if words.is_empty() => under_cursor(state),
        None => playlist_named(state, words).map(Edit::Remove),
    };
    let edit = match target {
        Ok(edit) => edit,
        Err(msg) => return fail(state, &msg),
    };
    match edit {
        Edit::Remove(p) if p.uri == model::LIKED_URI => fail(state, "Liked Songs can't be removed."),
        // The one change nothing here can undo.
        Edit::Remove(p) if confirmed.as_ref() != Some(&p.uri) => {
            let verb = if p.owned { "delete" } else { "remove" };
            let prompt = format!("Press Enter again to {verb} “{}”, or Esc to cancel.", p.name);
            state.nav.confirm = Some((p.uri.clone(), prompt));
            vec![]
        }
        Edit::Unsave(album) => match state.store.library_says(&album.uri) {
            Some(true) => send_edit(state, Edit::Unsave(album)),
            Some(false) => fail(state, &not_saved(&album.name)),
            None => check_first(state, Edit::Unsave(album)),
        },
        _ => send_edit(state, edit),
    }
}

/// The list `:remove song:<name>` looks in: Liked Songs, or the user's own
/// playlist named after `in:`.
pub(in crate::app) fn song_list(state: &App, name: Option<&str>) -> Result<model::Playlist, String> {
    let liked = || model::Playlist {
        uri: model::LIKED_URI.into(),
        name: "Liked Songs".into(),
        track_count: 0,
        owned: true,
        version: None,
    };
    let Some(name) = name else { return Ok(liked()) };
    let list = playlist_named(state, name)?;
    if list.owned {
        Ok(list)
    } else {
        Err(format!("“{}” isn't your playlist, so you can't remove its songs.", list.name))
    }
}

/// Find something added by name: in the list loaded here if all of it is, else
/// the effect reads it from disk or Spotify.
pub(in crate::app) fn look_up(state: &mut App, among: Added, name: &str) -> Vec<Effect> {
    fn whole<T>(list: &Listing<T>) -> bool {
        settled(list) && !list.has_more()
    }
    let lookup = Lookup { among, name: name.to_string() };
    let found = match &lookup.among {
        Added::Albums => whole(&state.store.albums).then(|| lookup.albums(&state.store.albums.items)),
        Added::Artists => whole(&state.store.artists).then(|| lookup.artists(&state.store.artists.items)),
        Added::Songs(list) => {
            let open = state.nav.list() == Some(list.uri.as_str());
            let songs = if open { Some(state.songs()) } else { state.store.fresh(&list.uri) };
            songs.filter(|l| whole(l)).map(|l| lookup.songs(&l.items, list))
        }
    };
    if let Some(found) = found {
        return remove_found(state, &lookup, found);
    }
    send_change(state, Effect::ReadAdded(lookup))
}

/// A list read whole stays, so the next lookup, or opening it, costs nothing.
pub(in crate::app) fn keep_list(state: &mut App, lookup: &Lookup, all: Listed) -> Vec<Effect> {
    fn page<T>(items: Vec<T>) -> Page<T> {
        Page { offset: 0, total: items.len() as u32, skipped: 0, items }
    }
    match all {
        Listed::Albums(all) if !state.store.albums.loading => {
            let selected = std::mem::take(&mut state.nav.lib_cursors[2]).selected;
            state.store.albums = Listing::empty();
            let fx = event(state, Action::LoadedAlbums(page(all)));
            state.nav.lib_cursors[2].selected = selected.min(state.store.albums.items.len().saturating_sub(1));
            fx
        }
        Listed::Artists(all) if !state.store.artists.loading => {
            let selected = std::mem::take(&mut state.nav.lib_cursors[1]).selected;
            state.store.artists = Listing::empty();
            let fx = event(state, Action::LoadedArtists(page(all)));
            state.nav.lib_cursors[1].selected = selected.min(state.store.artists.items.len().saturating_sub(1));
            fx
        }
        Listed::Songs(all) => {
            let Added::Songs(list) = &lookup.among else { return vec![] };
            let open = state.nav.list() == Some(list.uri.as_str());
            // Not over a page on its way.
            if open && !settled(state.songs()) {
                return vec![];
            }
            if !open && state.store.held(&list.uri).is_none() {
                state.nav.cursors.remove(&list.uri);
            }
            let mut songs = Listing::empty();
            songs.absorb(page(all));
            if let Some(cursor) = state.nav.cursors.get_mut(&list.uri) {
                cursor.selected = cursor.selected.min(songs.items.len().saturating_sub(1));
            }
            // A list taken in off screen mustn't push out the one on screen.
            if let Some(shown) = state.nav.list() {
                state.store.show(shown);
            }
            state.store.put(&list.uri, songs);
            vec![]
        }
        _ => vec![],
    }
}

/// One match goes; none, or more than one, removes nothing and says so.
pub(in crate::app) fn remove_found(state: &mut App, lookup: &Lookup, mut found: Vec<Edit>) -> Vec<Effect> {
    match found.len() {
        0 => fail(state, &lookup.not_found()),
        1 => send_edit(state, found.remove(0)),
        _ => fail(state, &lookup.several(&found)),
    }
}

/// What `:remove` alone takes: the row, song or card under the cursor in the
/// active panel. An album's songs aren't the user's to remove, so inside one
/// it's the album; and an empty playlist has no song to take, so it's the
/// playlist.
pub(in crate::app) fn under_cursor(state: &App) -> Result<Edit, String> {
    let picked = match (state.nav.focus, &state.nav.screen) {
        (Pane::Library, _) => {
            let filter = state.nav.lib_filter();
            match state.nav.lib_mode {
                LibraryMode::Playlists => state.playlists().picked(filter).cloned().map(Edit::Remove),
                LibraryMode::Albums => state.albums().picked(filter).cloned().map(Edit::Unsave),
                LibraryMode::Artists => state.artists().picked(filter).cloned().map(Edit::Unfollow),
            }
        }
        (Pane::Tracks, Screen::Artist(_)) => album_target(state).map(Edit::Unsave),
        (Pane::Tracks, Screen::Tracks(_)) => match state.nav.list() {
            Some(open) if open.starts_with("spotify:album:") => album_target(state).map(Edit::Unsave),
            Some(open) => {
                // Still loading or failed isn't empty.
                let songs = state.songs();
                let empty = songs.items.is_empty() && !songs.loading && !songs.failed;
                match state.store.playlists.items.iter().find(|p| empty && p.uri == open) {
                    Some(p) => Some(Edit::Remove(p.clone())),
                    None => Some(song_out_of(state, open)?),
                }
            }
            None => None,
        },
        (Pane::Tracks, Screen::Settings { .. }) => None,
    };
    picked.ok_or_else(|| "Put the cursor on what to remove first.".into())
}

pub(in crate::app) fn song_out_of(state: &App, open: &str) -> Result<Edit, String> {
    let track = picked_song(state).ok_or("Put the cursor on a song first.")?;
    if open == model::LIKED_URI {
        return Ok(Edit::Unlike(track));
    }
    match state.store.playlists.items.iter().find(|p| p.uri == open && p.owned) {
        Some(p) => Ok(Edit::TakeOut { playlist: p.clone(), track }),
        None => Err(format!(
            "“{}” isn't in a list of yours here. Open Liked Songs or your own playlist to remove it.",
            track.title
        )),
    }
}

/// Deleting can't be undone here, so part of a name or a shared one isn't enough.
pub(in crate::app) fn playlist_named(state: &App, name: &str) -> Result<model::Playlist, String> {
    let wanted = plain(name);
    match &state.store.playlists_where(|n| n == wanted)[..] {
        _ if !settled(&state.store.playlists) => Err(NOT_LOADED.into()),
        [] => Err(format!("No playlist named “{name}”.")),
        [p] => Ok(p.clone()),
        many => {
            Err(format!("{} playlists are named “{name}”. Put the cursor on the one you mean instead.", many.len()))
        }
    }
}

/// Nothing here can tell, so Spotify is asked and the change waits for it.
pub(in crate::app) fn check_first(state: &mut App, edit: Edit) -> Vec<Effect> {
    let uri = edit.uri().to_string();
    state.changing = true;
    state.pending_check = Some(edit);
    // The page may have asked already: then its answer serves.
    check_saved(&mut state.sync, &state.store, &uri).into_iter().collect()
}

/// The check a change waited for is in. Only what was added can be removed, and
/// only what wasn't is added (`send_edit` says so otherwise).
pub(in crate::app) fn change_checked(state: &mut App, uri: &str) -> Vec<Effect> {
    let Some(edit) = state.pending_check.take_if(|e| e.uri() == uri) else {
        return vec![];
    };
    state.changing = false;
    match (edit, state.store.library_says(uri)) {
        (Edit::Like(t), Some(_)) => send_edit(state, Edit::Like(t)),
        (Edit::Like(_), None) => fail(state, "Couldn't check your Liked Songs, so nothing was liked. Try again."),
        (Edit::Unsave(album), Some(false)) => fail(state, &not_saved(&album.name)),
        (edit, Some(true)) => send_edit(state, edit),
        _ => fail(state, "Couldn't check your library, so nothing was removed. Try again."),
    }
}

pub(in crate::app) fn not_saved(album: &str) -> String {
    format!("“{album}” isn't in your albums, so there's nothing to remove.")
}

pub(in crate::app) fn open_artist_page(state: &App) -> Option<model::Artist> {
    match &state.nav.screen {
        Screen::Artist(p) => Some(model::Artist { uri: p.uri.clone(), name: p.name.clone() }),
        Screen::Tracks(_) | Screen::Settings { .. } => None,
    }
}

/// `:add <playlist>`: the song under the cursor in `[2]`, to the playlist with
/// that name, or the only one whose name starts with it. Any case.
pub(in crate::app) fn add_command(state: &mut App, name: &str) -> Vec<Effect> {
    if name.is_empty() {
        return fail(state, "Usage: :add <playlist name>");
    }
    let Some(track) = picked_song(state) else {
        return fail(state, "Put the cursor on a song first.");
    };
    if !settled(&state.store.playlists) {
        return fail(state, NOT_LOADED);
    }
    let wanted = plain(name);
    let mut found = state.store.playlists_where(|n| n == wanted);
    let exact = !found.is_empty();
    if !exact {
        found = state.store.playlists_where(|n| n.starts_with(&wanted));
    }
    // Liked Songs has its own command, so it never stands in another's way.
    if found.len() > 1 {
        found.retain(|p| p.uri != model::LIKED_URI);
    }
    match &found[..] {
        [] => fail(state, &format!("No playlist starts with “{name}”.")),
        [p] if p.uri == model::LIKED_URI => fail(state, "Use :like to add to Liked Songs."),
        [p] => send_edit(state, Edit::Add { playlist: p.clone(), track }),
        many if exact => fail(state, &format!("{} playlists are named “{name}”.", many.len())),
        many => {
            let names: Vec<&str> = many.iter().take(3).map(|p| p.name.as_str()).collect();
            let more = if many.len() > 3 { " …" } else { "" };
            fail(state, &format!("Which one? {}{more}", names.join(", ")))
        }
    }
}

pub(in crate::app) const NOT_LOADED: &str = "Your playlists haven't loaded yet.";

pub(in crate::app) fn send_edit(state: &mut App, edit: Edit) -> Vec<Effect> {
    if let Some(msg) = already_done(state, &edit) {
        set_notice(state, edit_icon(&edit), msg);
        return vec![];
    }
    send_change(state, Effect::Edit(edit))
}

pub(in crate::app) const STILL_CHANGING: &str = "One change at a time: the last one is still on its way.";

/// The commands that write to the user's library, one item each.
pub(in crate::app) const CHANGES: [&str; 6] = ["like", "save", "follow", "add", "remove", "new"];

/// Pasted or scripted, only the first change goes out, however far apart they
/// come: it goes by how the command was typed, so there's no wait to outlast.
pub(in crate::app) fn change_refused(state: &mut App) -> Option<&'static str> {
    let machine = state.nav.typing.by_machine();
    let batch = std::mem::replace(&mut state.batch, machine);
    if machine && batch {
        return Some("Only the first command of a batch is sent. Type the next one by hand.");
    }
    state.changing.then_some(STILL_CHANGING)
}

pub(in crate::app) fn send_change(state: &mut App, change: Effect) -> Vec<Effect> {
    state.changing = true;
    if let Effect::Edit(Edit::Like(track) | Edit::Unlike(track)) = &change {
        state.own_likes.insert(track.uri.clone());
    }
    vec![change]
}

/// The song picked in the track list in `[2]`, else the one playing.
pub(in crate::app) fn song_target(state: &App) -> Option<Track> {
    picked_song(state).or_else(|| state.player.track.clone())
}

/// The card picked on an artist page, or the album open in `[2]`.
pub(in crate::app) fn album_target(state: &App) -> Option<model::Album> {
    match &state.nav.screen {
        Screen::Artist(page) => {
            let page = page.with(state.store.discography(&page.uri));
            let r = page.shown()?.items.get(*page.choices().get(page.selected)?)?;
            Some(model::Album {
                uri: r.uri.clone(),
                name: r.name.clone(),
                artist: page.name.clone(),
                cover_url: r.cover_url.clone().map(Into::into),
                track_count: Some(r.track_count),
            })
        }
        Screen::Tracks(_) => {
            let uri = state.nav.list().map(Uri::from).filter(|c| c.starts_with("spotify:album:"))?;
            let first = state.songs().items.first();
            Some(model::Album {
                name: state.context_name(&uri).or_else(|| first.map(|t| t.album.clone())).unwrap_or_default(),
                artist: first.map(|t| t.artist_line()).unwrap_or_default(),
                cover_url: first.and_then(|t| t.cover_url.clone()),
                track_count: Some(state.songs().total),
                uri,
            })
        }
        Screen::Settings { .. } => None,
    }
}

/// The loaded lists already show the addition is done. Removals only ever
/// start from something that's there.
pub(in crate::app) fn already_done(state: &App, edit: &Edit) -> Option<String> {
    let holds = |list: &str, track: &Track| {
        let open = state.nav.list() == Some(list);
        let loaded = if open { Some(state.songs()) } else { state.store.held(list) };
        loaded.is_some_and(|l| l.items.iter().any(|i| i.uri == track.uri))
    };
    match edit {
        Edit::Like(t) => {
            (state.store.liked_says(&t.uri) == Some(true)).then(|| format!("“{}” is already in Liked Songs", t.title))
        }
        Edit::Save(a) => state.store.in_library(&a.uri).then(|| format!("“{}” is already in your library", a.name)),
        Edit::Follow(a) => state.store.in_library(&a.uri).then(|| format!("Already following {}", a.name)),
        // Not among those loaded, the effect checks disk, then Spotify.
        Edit::Add { playlist, track } => holds(&playlist.uri, track).then(|| already_in(track, playlist)),
        Edit::Unlike(_) | Edit::Unsave(_) | Edit::Unfollow(_) | Edit::Remove(_) | Edit::TakeOut { .. } => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Request<'a> {
    Album(&'a str),
    Artist(&'a str),
    /// `list`: the playlist after `in:`; Liked Songs without one.
    Song {
        name: &'a str,
        list: Option<&'a str>,
    },
}

/// `None`: not the `kind:name` form. `Err`: it is, misused (its usage).
pub fn parse_removal(words: &str) -> Option<Result<Request<'_>, &'static str>> {
    let (kind, rest) = words.split_once(':')?;
    let name = rest.trim();
    let or_usage = |request, usage| if name.is_empty() { Err(usage) } else { Ok(request) };
    Some(match kind.trim().to_lowercase().as_str() {
        "album" => or_usage(Request::Album(name), "Usage: :remove album:<name>"),
        "artist" => or_usage(Request::Artist(name), "Usage: :remove artist:<name>"),
        "song" => parse_song(rest),
        _ => return None,
    })
}

fn parse_song(rest: &str) -> Result<Request<'_>, &'static str> {
    const IN: &str = " in:";
    // The last one, so a title may hold it too.
    let (name, list) = match rest.to_ascii_lowercase().rfind(IN) {
        Some(at) => (rest[..at].trim(), Some(rest[at + IN.len()..].trim())),
        None => (rest.trim(), None),
    };
    if name.is_empty() || list == Some("") {
        return Err("Usage: :remove song:<name>, or song:<name> in:<playlist>");
    }
    Ok(Request::Song { name, list })
}

impl Lookup {
    pub fn found_in(&self, listed: &Listed) -> Vec<Edit> {
        match (listed, &self.among) {
            (Listed::Albums(all), _) => self.albums(all),
            (Listed::Artists(all), _) => self.artists(all),
            (Listed::Songs(all), Added::Songs(list)) => self.songs(all, list),
            (Listed::Songs(_), _) => vec![],
        }
    }

    pub fn albums(&self, all: &[Album]) -> Vec<Edit> {
        self.matches(all, Edit::Unsave)
    }

    pub fn artists(&self, all: &[Artist]) -> Vec<Edit> {
        self.matches(all, Edit::Unfollow)
    }

    pub fn songs(&self, all: &[Track], list: &Playlist) -> Vec<Edit> {
        self.matches(all, |track| {
            if list.uri == LIKED_URI {
                Edit::Unlike(track)
            } else {
                Edit::TakeOut { playlist: list.clone(), track }
            }
        })
    }

    /// The removal of each match; copies of one song count once.
    fn matches<T: Named + Clone>(&self, all: &[T], remove: impl Fn(T) -> Edit) -> Vec<Edit> {
        let wanted = plain(&self.name);
        let mut found: Vec<Edit> = Vec::new();
        for edit in all.iter().filter(|i| plain(i.name()) == wanted).cloned().map(remove) {
            if !found.iter().any(|f| f.uri() == edit.uri()) {
                found.push(edit);
            }
        }
        found
    }

    pub fn place(&self) -> &str {
        match &self.among {
            Added::Albums => "your albums",
            Added::Artists => "the artists you follow",
            Added::Songs(list) => &list.name,
        }
    }

    pub fn not_found(&self) -> String {
        format!("“{}” isn't in {}, so there's nothing to remove.", self.name, self.place())
    }

    /// More than one has the name: none goes until the user points at it.
    pub fn several(&self, found: &[Edit]) -> String {
        let by: Vec<String> = found
            .iter()
            .filter_map(|edit| match edit {
                Edit::Unsave(a) => Some(a.artist.clone()),
                Edit::Unlike(t) | Edit::TakeOut { track: t, .. } => Some(t.artist_line()),
                _ => None,
            })
            .filter(|by| !by.is_empty())
            .collect();
        let by = if by.is_empty() { String::new() } else { format!(" (by {})", by.join("; ")) };
        let how = match self.among {
            Added::Songs(_) => "Open it, put the cursor on one, then :remove.",
            _ => "Put the cursor on one in the library, then :remove.",
        };
        format!("{} in {} are named “{}”{by}. {how}", found.len(), self.place(), self.name)
    }
}

/// ←/→ on a settings row. Shuffle and repeat go the same way as their keys.
pub(in crate::app) fn change_setting(state: &mut App, row: Row, delta: i32) -> Vec<Effect> {
    match row {
        Row::Shuffle => return perform(state, Intent::ToggleShuffle),
        Row::Repeat => {
            // Three modes in a ring: one back is two on.
            for _ in 0..delta.rem_euclid(3) {
                perform(state, Intent::CycleRepeat);
            }
        }
        Row::LibraryWidth => state.resize_library(2 * delta),
        Row::TrackView => {
            state.settings.track_view =
                if state.settings.track_view == ViewMode::List { ViewMode::Compact } else { ViewMode::List };
        }
        Row::ArtistView => {
            state.settings.artist_view =
                if state.settings.artist_view == ViewMode::Grid { ViewMode::List } else { ViewMode::Grid };
        }
        Row::AlbumColumn => state.settings.album_column = !state.settings.album_column,
        Row::TimeColumn => state.settings.time_column = !state.settings.time_column,
        Row::CoverEra => state.settings.cover_era = state.settings.cover_era.step(delta),
    }
    vec![]
}

/// `:view:list` / `:view:compact` on a track list, `:view:grid` / `:view:list`
/// on an artist page.
pub(in crate::app) fn set_view(state: &mut App, view: ViewMode) -> Vec<Effect> {
    match (&state.nav.screen, view) {
        (Screen::Tracks(_), ViewMode::List | ViewMode::Compact) => state.settings.track_view = view,
        (Screen::Artist(_), ViewMode::List | ViewMode::Grid) => state.settings.artist_view = view,
        (_, ViewMode::Grid) => return fail(state, ":view:grid is only available on an artist page."),
        (_, ViewMode::Compact) => return fail(state, ":view:compact is only available inside a playlist or album."),
        (Screen::Settings { .. }, ViewMode::List) => return fail(state, "The settings have no list view."),
    }
    vec![]
}

/// `:col:album` / `:col:time`: hide that column of the track list, or show it.
pub(in crate::app) fn toggle_column(state: &mut App, row: Row) -> Vec<Effect> {
    if !matches!(state.nav.screen, Screen::Tracks(_)) {
        return fail(state, ":col is only available inside a playlist or album.");
    }
    change_setting(state, row, 1)
}

/// `:sort:title|album|artist|time` on a track list, `:sort:title|year` on an
/// artist page. `:asc` or `:desc` sets the direction; without, the same column
/// again turns it around. `:sort` alone gives the usual order back. The cursor
/// goes to the top. What's only partly here is read to its end first, and shows
/// sorted once it is.
pub(in crate::app) fn sort_view(state: &mut App, words: Option<(SortBy, Option<bool>)>) -> Vec<Effect> {
    let now = match &state.nav.screen {
        Screen::Artist(page) => page.sort,
        Screen::Tracks(_) => state.track_cursor().sort,
        Screen::Settings { .. } => None,
    };
    let sort = words.map(|(by, desc)| Sort::toward(by, desc, now));
    let by = sort.map(|s| s.by);
    match state.nav.screen {
        Screen::Artist(_) if matches!(by, Some(SortBy::Album | SortBy::Artist | SortBy::Time)) => {
            fail(state, "An artist page sorts by title or year.")
        }
        Screen::Artist(_) => sort_releases(state, sort),
        Screen::Tracks(_) if by == Some(SortBy::Year) => fail(state, ":sort:year is only available on an artist page."),
        Screen::Tracks(_) if sortable(state) => sort_songs(state, sort),
        Screen::Tracks(_) | Screen::Settings { .. } => {
            fail(state, ":sort is only available inside a playlist, an album, Liked Songs or an artist page.")
        }
    }
}

/// Between two `:refresh`.
pub(in crate::app) const REFRESH_EVERY: Duration = Duration::from_secs(30);

/// `:refresh`: ask again for what the active panel couldn't load, or whether
/// the playlists or songs it shows changed in another app.
pub(in crate::app) fn refresh_command(state: &mut App) -> Vec<Effect> {
    let (loading, failed) = match (state.nav.focus, &state.nav.screen) {
        (Pane::Library, _) => match state.nav.lib_mode {
            LibraryMode::Playlists => (state.store.playlists.loading, state.store.playlists.failed),
            LibraryMode::Artists => (state.store.artists.loading, state.store.artists.failed),
            LibraryMode::Albums => (state.store.albums.loading, state.store.albums.failed),
        },
        (Pane::Tracks, Screen::Tracks(_)) => (state.songs().loading, state.songs().failed),
        (Pane::Tracks, Screen::Artist(page)) => {
            let page = page.with(state.store.discography(&page.uri));
            (page.shown().is_some_and(|list| list.loading), !page.shown_read())
        }
        (Pane::Tracks, Screen::Settings { .. }) => (false, false),
    };
    // A list of the user's own may have changed in another app.
    let songs = state.nav.list().map(Uri::from).filter(|_| state.nav.focus == Pane::Tracks);
    let recheck = match (&songs, &state.nav.screen) {
        (None, _) => state.nav.focus == Pane::Library && state.nav.lib_mode == LibraryMode::Playlists,
        (Some(uri), Screen::Tracks(_)) => uri == model::LIKED_URI || uri.starts_with("spotify:playlist:"),
        _ => false,
    };
    if loading || songs.as_ref().is_some_and(|uri| state.sync.updating(uri)) || state.sync.recheck.is_some() {
        return fail(state, "It's still loading.");
    }
    if !failed && recheck && state.changing {
        return fail(state, STILL_CHANGING);
    }
    if !failed && !recheck {
        return fail(state, "This panel loaded fine, so there's nothing to refresh.");
    }
    if let Some(left) = state.sync.refreshed_at.and_then(|at| REFRESH_EVERY.checked_sub(at.elapsed())) {
        return fail(state, &format!("You can refresh again in {}s.", left.as_secs() + 1));
    }
    state.sync.refreshed_at = Some(Instant::now());
    if !failed {
        return ask_recheck(&mut state.sync, songs);
    }
    match (state.nav.focus, &state.nav.screen) {
        // Switching to a list that failed asks for it again.
        (Pane::Library, _) => perform(state, Intent::SetLibraryMode(state.nav.lib_mode)),
        (Pane::Tracks, Screen::Artist(_)) => load_releases(state),
        (Pane::Tracks, Screen::Tracks(_)) => reload_list(state),
        (Pane::Tracks, Screen::Settings { .. }) => vec![],
    }
}

/// Apply a parsed command. The name part costs nothing; the type part reads
/// only what isn't here yet.
pub fn apply(state: &mut App, cmd: Command) -> Vec<Effect> {
    match cmd {
        Command::Name(name) => set_name(state, &name),
        Command::Release(filter, name) => {
            // Off the artist page `set_release` refuses, so the name stays as is.
            if let (Some(name), Screen::Artist(page)) = (name, &mut state.nav.screen) {
                page.name_filter = name.to_string();
                page.selected = 0;
            }
            set_release(state, filter)
        }
    }
}

/// Only on the artist page itself, not on a release opened from it.
pub(in crate::app) fn set_release(state: &mut App, filter: ReleaseFilter) -> Vec<Effect> {
    let Screen::Artist(page) = &mut state.nav.screen else {
        set_error(state, "Filters work on an artist page.".into());
        return vec![];
    };
    if page.filter == filter {
        return vec![];
    }
    page.filter = filter;
    page.selected = 0;
    let mut fx = load_releases(state);
    fx.extend(read_to_sort(state));
    fx
}

/// The focused panel's list by name. No call: more is read only when ↓ asks
/// at the last match.
pub(in crate::app) fn set_name(state: &mut App, name: &str) -> Vec<Effect> {
    match state.nav.focus {
        Pane::Library => {
            state.nav.lib_filters[state.nav.lib_mode.index()] = name.to_string();
            move_library(state, 0);
        }
        Pane::Tracks => match &mut state.nav.screen {
            Screen::Artist(page) => {
                page.name_filter = name.to_string();
                page.selected = 0;
            }
            Screen::Tracks(_) => {
                state.nav.set_list_filter(name.to_string());
                let to = state.rows().moved(name, 0);
                state.select_song(to);
            }
            Screen::Settings { .. } => set_error(state, "There's nothing to filter on this page.".into()),
        },
    }
    vec![]
}

/// A playlist, an album or Liked Songs; not search results.
pub(in crate::app) fn sortable(state: &App) -> bool {
    state
        .nav
        .list()
        .is_some_and(|c| c == model::LIKED_URI || c.starts_with("spotify:playlist:") || c.starts_with("spotify:album:"))
}

/// 1 call per 50 songs not on disk.
pub(in crate::app) fn sort_songs(state: &mut App, sort: Option<Sort>) -> Vec<Effect> {
    if state.track_cursor().sort == sort {
        return vec![];
    }
    state.sort_songs_by(sort);
    to_top(state);
    if sort.is_some() && (state.songs().has_more() || state.songs().loading) {
        set_notice(state, "\u{21bb}", "Reading the rest of the list to sort it.".into());
        return request_more_tracks(state);
    }
    vec![]
}

pub(in crate::app) fn to_top(state: &mut App) {
    let first = state.rows().matching(state.nav.list_filter()).first().copied();
    state.select_song(first.unwrap_or(0));
}

/// 1 call per 10 releases still missing of what the type filter shows.
pub(in crate::app) fn sort_releases(state: &mut App, sort: Option<Sort>) -> Vec<Effect> {
    let Screen::Artist(page) = &mut state.nav.screen else { return vec![] };
    if page.sort == sort {
        return vec![];
    }
    page.sort = sort;
    page.selected = 0;
    if sort.is_some() && !page.with(state.store.discography(&page.uri)).fully_loaded() {
        set_notice(state, "\u{21bb}", "Reading the rest of the releases to sort them.".into());
        return read_to_sort(state);
    }
    vec![]
}
