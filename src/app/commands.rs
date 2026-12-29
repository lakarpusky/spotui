//! What the user asked for, by a key or a `:` command, and doing it.

use crate::app::app::{fail, quit, WebLogin};
use crate::app::commands::changes::{add_command, library_command, remove_command, send_change};
use crate::app::commands::display::{change_setting, set_view, sort_view, toggle_column};
use crate::app::commands::line::submit;
use crate::app::commands::refresh::refresh_command;
use crate::app::model::{SearchCategory, Uri};
use crate::app::nav::cursor::{cursor, move_selection};
use crate::app::nav::filter::SortBy;
use crate::app::nav::open::{
    activate, back_to_list, close_settings, go_command, go_to_playing, open_artist, open_settings, play_artist_release,
};
use crate::app::nav::search::{close_overlay, open_search, search_edit, set_category, type_query};
use crate::app::nav::{filter, LibraryMode, Overlay, Pane, Screen, Typing};
use crate::app::player::transport::{connection_changed, skip, start_track};
use crate::app::player::Transport;
use crate::app::settings::{Row, ViewMode};
use crate::app::store::step;
use crate::app::sync::rest_then_page;
use crate::app::{model, sync, App, Effect};
use std::time::{Duration, Instant};

pub mod changes;
pub mod display;
pub mod line;
pub mod lookup;
pub mod refresh;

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
            sync::library(state, mode)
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
                let left = state.nav.list().map(str::to_string);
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
        Filter(cmd) => filter::apply(state, cmd),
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
