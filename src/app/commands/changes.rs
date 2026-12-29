//! `:like` `:save` `:follow` `:add` `:remove` `:new`: what to change, and whether to.

use crate::app::action::Edit;
use crate::app::app::event;
use crate::app::app::{fail, set_notice};
use crate::app::commands::lookup;
use crate::app::commands::lookup::{Added, Listed, Lookup, Request};
use crate::app::model::{Track, Uri};
use crate::app::nav::filter::plain;
use crate::app::nav::shown::picked_song;
use crate::app::nav::{LibraryMode, Pane, Screen};
use crate::app::ports::Page;
use crate::app::store::edits::{already_in, edit_icon, settled};
use crate::app::store::Listing;
use crate::app::sync::check_saved;
use crate::app::{model, Action, App, Effect};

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
        Ok(Edit::Like(t)) if t.uri.starts_with("spotify:track:") && liked_says(state, &t.uri).is_none() => {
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
    let target = match lookup::parse(words) {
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
    match &playlists_where(state, |n| n == wanted)[..] {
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
    check_saved(state, &uri).into_iter().collect()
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

/// Whether a song is liked, as far as anything here says: `None` when Liked
/// Songs isn't all here, so it could be further down.
pub(in crate::app) fn liked_says(state: &App, uri: &str) -> Option<bool> {
    if let Some(liked) = state.store.saved.get(uri) {
        return Some(*liked);
    }
    let songs = state.store.get(model::LIKED_URI)?;
    let whole = !songs.loading && !songs.failed && !songs.has_more() && songs.skipped == 0;
    if songs.items.iter().any(|t| t.uri == uri) {
        Some(true)
    } else {
        whole.then_some(false)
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
    let mut found = playlists_where(state, |n| n == wanted);
    let exact = !found.is_empty();
    if !exact {
        found = playlists_where(state, |n| n.starts_with(&wanted));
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

pub(in crate::app) fn playlists_where(state: &App, is: impl Fn(&str) -> bool) -> Vec<model::Playlist> {
    state.store.playlists.items.iter().filter(|p| is(&plain(&p.name))).cloned().collect()
}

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
            (liked_says(state, &t.uri) == Some(true)).then(|| format!("“{}” is already in Liked Songs", t.title))
        }
        Edit::Save(a) => state.store.in_library(&a.uri).then(|| format!("“{}” is already in your library", a.name)),
        Edit::Follow(a) => state.store.in_library(&a.uri).then(|| format!("Already following {}", a.name)),
        // Not among those loaded, the effect checks disk, then Spotify.
        Edit::Add { playlist, track } => holds(&playlist.uri, track).then(|| already_in(track, playlist)),
        Edit::Unlike(_) | Edit::Unsave(_) | Edit::Unfollow(_) | Edit::Remove(_) | Edit::TakeOut { .. } => None,
    }
}
