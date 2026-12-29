use crate::app::model::Connection;
use crate::app::nav::filter::{Sort, SortBy};
use crate::app::nav::open::{change_setting, go_command, load_releases, open_settings, read_to_sort};
use crate::app::nav::{filter, LibraryMode, Overlay, Pane, Screen};
use crate::app::reducer::edits::{
    add_command, change_refused, library_command, remove_command, send_change, CHANGES, STILL_CHANGING,
};
use crate::app::reducer::lists::{request_more_tracks, updating};
use crate::app::reducer::{apply_action, fail, quit, set_error, set_notice};
use crate::app::settings::{Row, ViewMode};
use crate::app::state::{Recheck, Typing};
use crate::app::{model, Action, AppState, Effect};
use std::time::{Duration, Instant};

pub(in crate::app) fn submit_command(state: &mut AppState) -> Vec<Effect> {
    let Overlay::Command { input } = &state.nav.overlay else {
        return vec![];
    };
    let line = input.trim().to_string();
    state.nav.overlay = Overlay::None;
    let confirmed = state.nav.confirm.take().map(|(uri, _)| uri);
    if let Some(cmd) = filter::parse(&line) {
        return match cmd {
            Ok(cmd) => filter::apply(state, cmd),
            Err(usage) => {
                set_error(state, usage);
                vec![]
            }
        };
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.is_empty() {
        return vec![];
    }
    if CHANGES.contains(&parts[0]) {
        if let Some(why) = change_refused(state) {
            return fail(state, why);
        }
    }
    match parts[0] {
        "new" if parts.len() > 1 => {
            let name = parts[1..].join(" ");
            send_change(state, Effect::CreatePlaylist { name })
        }
        "new" => {
            set_error(state, "Usage: :new <playlist name>".into());
            vec![]
        }
        "vol" | "volume" => match parts.get(1).and_then(|v| v.parse::<u8>().ok()) {
            Some(v) => {
                state.player.volume = v.min(100);
                vec![Effect::SetVolume(state.player.volume)]
            }
            None => {
                set_error(state, "Usage: :vol <0-100>".into());
                vec![]
            }
        },
        "play" | "pause" => {
            // Offline, the choice waits in `resume_on_reconnect`.
            let online = state.connection == Connection::Online;
            let playing = if online { state.player.is_playing() } else { state.player.resume_on_reconnect };
            if playing == (parts[0] == "play") {
                vec![]
            } else {
                apply_action(state, Action::TogglePlay)
            }
        }
        "shuffle" => apply_action(state, Action::ToggleShuffle),
        "repeat" => apply_action(state, Action::CycleRepeat),
        "quit" | "q" => quit(state),
        "logout" if parts.len() > 1 => fail(state, "Usage: :logout (no arguments)"),
        "logout" => {
            state.logout = true;
            quit(state)
        }
        "remove" => {
            let fx = remove_command(state, &parts[1..].join(" "), confirmed);
            if state.nav.confirm.is_some() {
                // Enter is judged alone, so confirming a pasted name works.
                state.nav.typing = Typing::default();
                state.nav.overlay = Overlay::Command { input: line };
            }
            fx
        }
        "settings" if parts.len() > 1 => fail(state, "Usage: :settings (no arguments)"),
        "settings" => open_settings(state),
        "refresh" if parts.len() > 1 => fail(state, "Usage: :refresh (no arguments)"),
        "refresh" => refresh_command(state),
        "add" => add_command(state, &parts[1..].join(" ")),
        cmd if cmd == "go" || cmd.starts_with("go:") => go_command(state, &line),
        cmd if cmd == "view" || cmd.starts_with("view:") => view_command(state, &line),
        cmd if cmd == "sort" || cmd.starts_with("sort:") => sort_command(state, &line),
        cmd if cmd == "col" || cmd.starts_with("col:") => column_command(state, &line),
        cmd @ ("like" | "save" | "follow") => {
            if parts.len() > 1 {
                set_error(state, format!("Usage: :{cmd} (no arguments)"));
                return vec![];
            }
            library_command(state, cmd)
        }
        _ => {
            set_error(state, format!("Unknown command: :{line}"));
            vec![]
        }
    }
}

/// `:view:list` / `:view:compact` on a track list, `:view:grid` / `:view:list`
/// on an artist page.
pub(in crate::app) fn view_command(state: &mut AppState, line: &str) -> Vec<Effect> {
    let view = match line.strip_prefix("view:") {
        Some("grid") => ViewMode::Grid,
        Some("list") => ViewMode::List,
        Some("compact") => ViewMode::Compact,
        _ => return fail(state, "Usage: :view:list, :view:grid or :view:compact"),
    };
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
pub(in crate::app) fn column_command(state: &mut AppState, line: &str) -> Vec<Effect> {
    let row = match line.strip_prefix("col:") {
        Some("album") => Row::AlbumColumn,
        Some("time") => Row::TimeColumn,
        _ => return fail(state, "Usage: :col:album or :col:time"),
    };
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
pub(in crate::app) fn sort_command(state: &mut AppState, line: &str) -> Vec<Effect> {
    let now = match &state.nav.screen {
        Screen::Artist(page) => page.sort,
        Screen::Tracks(_) => state.track_cursor().sort,
        Screen::Settings { .. } => None,
    };
    let sort = line.strip_prefix("sort:").and_then(|words| Sort::parse(words, now));
    if sort.is_none() && line != "sort" {
        let usage = "Usage: :sort:title, :sort:album, :sort:artist, :sort:time or :sort:year (:asc or :desc), or :sort";
        return fail(state, usage);
    }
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

/// A playlist, an album or Liked Songs; not search results.
pub(in crate::app) fn sortable(state: &AppState) -> bool {
    state
        .nav
        .list()
        .is_some_and(|c| c == model::LIKED_URI || c.starts_with("spotify:playlist:") || c.starts_with("spotify:album:"))
}

/// 1 call per 50 songs not on disk.
pub(in crate::app) fn sort_songs(state: &mut AppState, sort: Option<Sort>) -> Vec<Effect> {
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

pub(in crate::app) fn to_top(state: &mut AppState) {
    let first = state.rows().matching(state.nav.list_filter()).first().copied();
    state.select_song(first.unwrap_or(0));
}

/// 1 call per 10 releases still missing of what the type filter shows.
pub(in crate::app) fn sort_releases(state: &mut AppState, sort: Option<Sort>) -> Vec<Effect> {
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

/// Between two `:refresh`.
pub(in crate::app) const REFRESH_EVERY: Duration = Duration::from_secs(30);

/// `:refresh`: ask again for what the active panel couldn't load, or whether
/// the playlists or songs it shows changed in another app.
pub(in crate::app) fn refresh_command(state: &mut AppState) -> Vec<Effect> {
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
    let songs = state.nav.list().map(str::to_string).filter(|_| state.nav.focus == Pane::Tracks);
    let recheck = match (&songs, &state.nav.screen) {
        (None, _) => state.nav.focus == Pane::Library && state.nav.lib_mode == LibraryMode::Playlists,
        (Some(uri), Screen::Tracks(_)) => uri == model::LIKED_URI || uri.starts_with("spotify:playlist:"),
        _ => false,
    };
    if loading || songs.as_ref().is_some_and(|uri| updating(state, uri)) || state.recheck.is_some() {
        return fail(state, "It's still loading.");
    }
    if !failed && recheck && state.changing {
        return fail(state, STILL_CHANGING);
    }
    if !failed && !recheck {
        return fail(state, "This panel loaded fine, so there's nothing to refresh.");
    }
    if let Some(left) = state.refreshed_at.and_then(|at| REFRESH_EVERY.checked_sub(at.elapsed())) {
        return fail(state, &format!("You can refresh again in {}s.", left.as_secs() + 1));
    }
    state.refreshed_at = Some(Instant::now());
    if !failed {
        state.recheck = Some(Recheck::default());
        return vec![match songs {
            Some(uri) => Effect::RecheckList { uri },
            None => Effect::RecheckPlaylists,
        }];
    }
    match (state.nav.focus, &state.nav.screen) {
        // Switching to a list that failed asks for it again.
        (Pane::Library, _) => apply_action(state, Action::SetLibraryMode(state.nav.lib_mode)),
        (Pane::Tracks, Screen::Artist(_)) => load_releases(state),
        (Pane::Tracks, Screen::Tracks(_)) => {
            let Some(context) = state.nav.list().map(str::to_string) else { return vec![] };
            if let Some(list) = state.songs_mut() {
                list.loading = true;
            }
            vec![Effect::FetchTracks { context, offset: 0 }]
        }
        (Pane::Tracks, Screen::Settings { .. }) => vec![],
    }
}
