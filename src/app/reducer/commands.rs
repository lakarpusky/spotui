use super::*;

pub(super) fn submit_command(state: &mut AppState) -> Vec<Effect> {
    let Overlay::Command { input } = &state.overlay else {
        return vec![];
    };
    let line = input.trim().to_string();
    state.overlay = Overlay::None;
    let confirmed = state.confirm.take().map(|(uri, _)| uri);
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
                state.playback.volume = v.min(100);
                vec![Effect::SetVolume(state.playback.volume)]
            }
            None => {
                set_error(state, "Usage: :vol <0-100>".into());
                vec![]
            }
        },
        "play" | "pause" => {
            // Offline, the choice waits in `resume_on_reconnect`.
            let online = state.connection == Connection::Online;
            let playing = if online { state.playback.is_playing } else { state.resume_on_reconnect };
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
            if state.confirm.is_some() {
                // Enter is judged alone, so confirming a pasted name works.
                state.typing = Typing::default();
                state.overlay = Overlay::Command { input: line };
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
fn view_command(state: &mut AppState, line: &str) -> Vec<Effect> {
    let view = match line.strip_prefix("view:") {
        Some("grid") => ViewMode::Grid,
        Some("list") => ViewMode::List,
        Some("compact") => ViewMode::Compact,
        _ => return fail(state, "Usage: :view:list, :view:grid or :view:compact"),
    };
    match (&state.view, view) {
        (View::Tracks, ViewMode::List | ViewMode::Compact) => state.track_view = view,
        (View::Artist(_), ViewMode::List | ViewMode::Grid) => state.artist_view = view,
        (_, ViewMode::Grid) => return fail(state, ":view:grid is only available on an artist page."),
        (_, ViewMode::Compact) => return fail(state, ":view:compact is only available inside a playlist or album."),
        (View::Settings(_), ViewMode::List) => return fail(state, "The settings have no list view."),
    }
    vec![]
}

/// `:col:album` / `:col:time`: hide that column of the track list, or show it.
fn column_command(state: &mut AppState, line: &str) -> Vec<Effect> {
    let row = match line.strip_prefix("col:") {
        Some("album") => Row::AlbumColumn,
        Some("time") => Row::TimeColumn,
        _ => return fail(state, "Usage: :col:album or :col:time"),
    };
    if !matches!(state.view, View::Tracks) {
        return fail(state, ":col is only available inside a playlist or album.");
    }
    change_setting(state, row, 1)
}

/// `:sort:title|album|artist|time` on a track list, `:sort:title|year` on an
/// artist page. `:asc` or `:desc` sets the direction; without, the same column
/// again turns it around. `:sort` alone gives the usual order back. The cursor
/// goes to the top. What's only partly here is read to its end first, and shows
/// sorted once it is.
fn sort_command(state: &mut AppState, line: &str) -> Vec<Effect> {
    let now = match &state.view {
        View::Artist(page) => page.sort,
        View::Tracks => state.track_cursor().sort,
        View::Settings(_) => None,
    };
    let sort = line.strip_prefix("sort:").and_then(|words| Sort::parse(words, now));
    if sort.is_none() && line != "sort" {
        let usage = "Usage: :sort:title, :sort:album, :sort:artist, :sort:time or :sort:year (:asc or :desc), or :sort";
        return fail(state, usage);
    }
    let by = sort.map(|s| s.by);
    match state.view {
        View::Artist(_) if matches!(by, Some(SortBy::Album | SortBy::Artist | SortBy::Time)) => {
            fail(state, "An artist page sorts by title or year.")
        }
        View::Artist(_) => sort_releases(state, sort),
        View::Tracks if by == Some(SortBy::Year) => fail(state, ":sort:year is only available on an artist page."),
        View::Tracks if sortable(state) => sort_songs(state, sort),
        View::Tracks | View::Settings(_) => {
            fail(state, ":sort is only available inside a playlist, an album, Liked Songs or an artist page.")
        }
    }
}

/// A playlist, an album or Liked Songs; not search results.
fn sortable(state: &AppState) -> bool {
    state
        .active_context
        .as_deref()
        .is_some_and(|c| c == model::LIKED_URI || c.starts_with("spotify:playlist:") || c.starts_with("spotify:album:"))
}

/// 1 call per 50 songs not on disk.
fn sort_songs(state: &mut AppState, sort: Option<Sort>) -> Vec<Effect> {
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

pub(super) fn to_top(state: &mut AppState) {
    let first = state.rows().matching(&state.tracks_filter).first().copied();
    state.select_song(first.unwrap_or(0));
}

/// 1 call per 10 releases still missing of what the type filter shows.
fn sort_releases(state: &mut AppState, sort: Option<Sort>) -> Vec<Effect> {
    let View::Artist(page) = &mut state.view else { return vec![] };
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
pub(super) const REFRESH_EVERY: Duration = Duration::from_secs(30);

/// `:refresh`: ask again for what the active panel couldn't load, or whether
/// the playlists or songs it shows changed in another app.
pub(super) fn refresh_command(state: &mut AppState) -> Vec<Effect> {
    let (loading, failed) = match (state.focus, &state.view) {
        (Pane::Library, _) => match state.lib_mode {
            LibraryMode::Playlists => (state.store.playlists.loading, state.store.playlists.failed),
            LibraryMode::Artists => (state.store.artists.loading, state.store.artists.failed),
            LibraryMode::Albums => (state.store.albums.loading, state.store.albums.failed),
        },
        (Pane::Tracks, View::Tracks) => (state.songs().loading, state.songs().failed),
        (Pane::Tracks, View::Artist(page)) => {
            let page = page.with(state.store.discography(&page.uri));
            (page.shown().is_some_and(|list| list.loading), !page.shown_read())
        }
        (Pane::Tracks, View::Settings(_)) => (false, false),
    };
    // A list of the user's own may have changed in another app.
    let songs = state.active_context.clone().filter(|_| state.focus == Pane::Tracks);
    let recheck = match (&songs, &state.view) {
        (None, _) => state.focus == Pane::Library && state.lib_mode == LibraryMode::Playlists,
        (Some(uri), View::Tracks) => uri == model::LIKED_URI || uri.starts_with("spotify:playlist:"),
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
    match (state.focus, &state.view) {
        // Switching to a list that failed asks for it again.
        (Pane::Library, _) => apply_action(state, Action::SetLibraryMode(state.lib_mode)),
        (Pane::Tracks, View::Artist(_)) => load_releases(state),
        (Pane::Tracks, View::Tracks) => {
            let Some(context) = state.active_context.clone() else { return vec![] };
            if let Some(list) = state.songs_mut() {
                list.loading = true;
            }
            vec![Effect::FetchTracks { context, offset: 0 }]
        }
        (Pane::Tracks, View::Settings(_)) => vec![],
    }
}
