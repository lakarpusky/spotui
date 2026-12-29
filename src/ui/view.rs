//! From state to the frame: the screen's layout, its messages and the words derived
//! from state. Pure: no mutation of the app.

use crate::app::app::WebLogin;
use crate::app::filter::{ReleaseFilter, Sort, SortBy};
use crate::app::model::{Connection, Playlist, Release, ReleaseKind, RepeatMode};
use crate::app::nav::ArtistShown;
use crate::app::nav::{Overlay, Pane};
use crate::app::player::Player;
use crate::app::ports::PortError;
use crate::app::settings::{fit_width, library_max, Theme, TWO_PANES};
use crate::app::App;
use crate::ui::covers::Covers;
use crate::ui::theme;
use crate::ui::widgets::*;
use crate::util::{fmt_length, plural, truncate};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Color;
use ratatui::text::Span;
use ratatui::Frame;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

pub fn draw(f: &mut Frame, state: &App, view: &mut Viewports) {
    theme::use_light(state.settings.theme == Theme::Light);
    let area = f.area();
    let list_area = panes(f, area, state, view);

    match &state.nav.overlay {
        Overlay::Search { .. } => search_overlay(f, area, state, &mut view.search),
        // Over the bottom border, so it takes no row of its own.
        Overlay::Command { input } => {
            command_line(f, Rect { y: area.bottom().saturating_sub(1), height: 1.min(area.height), ..area }, input)
        }
        Overlay::None if state.nav.keys_open => key_panel(f, list_area, state),
        Overlay::None => {}
    }
    // Drawn last so it floats over the list and any overlay.
    if let Some((_, prompt)) = &state.nav.confirm {
        // Over anything else: Enter mustn't confirm what isn't on screen.
        toast(f, list_area, "⚠", prompt, theme::amber());
    } else if let Some(msg) =
        connection_notice(state).or_else(|| state.last_error.clone()).or_else(|| login_notice(state))
    {
        toast(f, list_area, "⚠", &msg, theme::amber());
    } else if let Some((icon, msg)) = &state.notice {
        toast(f, list_area, icon, msg, theme::green());
    } else if let Some((_, msg)) = state.retrying.last() {
        toast(f, list_area, "⚠", msg, theme::amber());
    }
    paint_theme(f.buffer_mut());
}

/// The theme's ground, and its body color for text given none: the terminal's own
/// colors may be the other theme's. Last, since `Clear` resets cells.
fn paint_theme(screen: &mut Buffer) {
    let colors = theme::colors();
    for cell in &mut screen.content {
        if cell.bg == Color::Reset {
            cell.bg = colors.ground;
        }
        if cell.fg == Color::Reset {
            cell.fg = colors.white;
        }
    }
}

/// Stays up until the stream is back, over any other error.
fn connection_notice(state: &App) -> Option<String> {
    let wait = state.reconnect_wait().map(|left| left.as_secs() + 1);
    Some(match (&state.connection, wait) {
        (Connection::Online | Connection::Connecting, _) => return None,
        (Connection::NoSound, _) => "The sound output stopped working, so songs can't play. Restart spotui.".into(),
        (Connection::Reconnecting, _) => "Lost the connection to Spotify. Reconnecting…".into(),
        (Connection::LoggingIn, Some(_)) => "Log in to Spotify in your browser.".into(),
        (Connection::LoggingIn, None) => {
            "Log in to Spotify in your browser. If you closed the page, press R to open it again.".into()
        }
        (Connection::Offline(why), Some(secs)) => format!("{why} You can press R again in {secs}s."),
        (Connection::Offline(why), None) => why.clone(),
    })
}

/// Stays up like the stream's, but under any error, which says more.
fn login_notice(state: &App) -> Option<String> {
    let wait = state.reconnect_wait().map(|left| left.as_secs() + 1);
    Some(match (state.web_login, wait) {
        (WebLogin::Good, _) => return None,
        (WebLogin::ClientRefused, _) => PortError::ClientRefused.to_string(),
        (WebLogin::Expired, None) => "Spotify login expired. Press R to log in again.".into(),
        (WebLogin::Expired, Some(secs)) => format!("Spotify login expired. You can press R again in {secs}s."),
        (WebLogin::InBrowser, Some(_)) => "Log in to Spotify in your browser.".into(),
        (WebLogin::InBrowser, None) => {
            "Log in to Spotify in your browser. If you closed the page, press R to open it again.".into()
        }
    })
}

/// Draws both panes and returns the track list's area.
fn panes(f: &mut Frame, area: Rect, state: &App, view: &mut Viewports) -> Rect {
    view.one_pane = area.width < TWO_PANES;
    // With one pane nothing limits the saved width, so settings shows it.
    view.library_max = if view.one_pane { fit_width(i32::MAX) } else { library_max(area.width) };
    if view.one_pane {
        return match state.nav.focus {
            Pane::Library => library_pane(f, area, state, &mut view.library, &mut view.hits, Some(&mut view.covers)),
            Pane::Tracks => tracks_pane(f, area, state, view),
        };
    }
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(state.settings.lib_width.min(view.library_max)), Constraint::Min(20)])
        .split(area);

    library_pane(f, cols[0], state, &mut view.library, &mut view.hits, None);
    tracks_pane(f, cols[1], state, view)
}

/// Scroll positions of the on-screen lists. Display-only, so it lives in the
/// UI layer (owned by the runtime) and the core never sees it.
#[derive(Default)]
pub struct Viewports {
    /// Playlists, artists, albums.
    pub(in crate::ui) library: [usize; 3],
    pub(in crate::ui) tracks: usize,
    pub(in crate::ui) artist: usize,
    /// Cards per row on the artist page, as last drawn.
    pub(in crate::ui) artist_cols: u16,
    /// The library pane's limit in the window as last drawn, and whether it
    /// showed only one pane.
    pub(in crate::ui) library_max: u16,
    pub(in crate::ui) one_pane: bool,
    pub(in crate::ui) search: usize,
    /// What each list shows (playlists, artists, albums, songs, releases),
    /// kept while the state is the same.
    pub(in crate::ui) hits: [Option<Vec<usize>>; 5],
    /// What the terminal can draw, and the images it holds.
    pub covers: Covers,
}

impl Viewports {
    /// The state changed: what the lists show is worked out again.
    pub fn forget_lists(&mut self) {
        self.hits = Default::default();
    }

    pub fn artist_cols(&self) -> u16 {
        self.artist_cols.max(1)
    }

    pub fn layout(&self) -> (u16, bool) {
        (self.library_max, self.one_pane)
    }
}

/// Where the list sits in the trail: "Artist › Album" when opened from an
/// artist page, otherwise the list's name, or "TRACKS".
pub fn list_name(state: &App) -> String {
    if state.nav.list() == Some("spotui:search") {
        return match &state.search_query {
            Some(q) => format!("SEARCH RESULTS · “{q}”"),
            None => "SEARCH RESULTS".into(),
        };
    }
    let ctx = state.nav.list();
    // ✓ on a saved album, as on a followed artist's page.
    let mark = match ctx {
        Some(c) if c.starts_with("spotify:album:") && state.store.in_library(c) => " ✓",
        _ => "",
    };
    let Some(page) = state.nav.back.last().and_then(|a| state.nav.pages.get(a)) else {
        let name = ctx.and_then(|c| state.context_name(c)).unwrap_or_else(|| "TRACKS".into());
        return format!("{name}{mark}");
    };
    let artist = if page.name.is_empty() { "Artist" } else { page.name.as_str() };
    // A page restored from the last session has no releases until it's opened.
    let leaf = ctx
        .and_then(|c| {
            state.store.discography(&page.uri).release(c).map(|r| r.name.clone()).or_else(|| state.context_name(c))
        })
        .unwrap_or_else(|| "TRACKS".into());
    format!("{artist} › {leaf}{mark}")
}

/// "sort: title ↑", for the pane's title.
pub fn sort_label(sort: Sort) -> String {
    let by = match sort.by {
        SortBy::Title => "title",
        SortBy::Album => "album",
        SortBy::Artist => "artist",
        SortBy::Time => "time",
        SortBy::Year => "year",
    };
    format!("sort: {by} {}", if sort.desc { '↓' } else { '↑' })
}

/// "21 releases" (albums + singles). None until the artist's releases have
/// been seen (the row shows "Artist").
pub fn catalog_label(total: Option<&u32>) -> Option<String> {
    Some(match *total? {
        0 => "No releases".into(),
        n => plural(n, "release", "releases"),
    })
}

/// "42 tracks · 2h 41m"; the length appears once it's been worked out (and cached).
pub fn track_count_label(n: u32) -> String {
    match n {
        0 => "No tracks".to_string(),
        1 => "1 track".to_string(),
        n => format!("{n} tracks"),
    }
}

/// `Artist · 12 tracks · 45m`. The artist is cut to fit, so the count stays visible.
pub fn album_info(artist: &str, count: Option<u32>, length: Option<Duration>, width: usize) -> String {
    let Some(n) = count else { return artist.to_string() };
    let mut info = track_count_label(n);
    if let Some(d) = length.filter(|d| !d.is_zero()) {
        info = format!("{info} · {}", fmt_length(d));
    }
    let room = width.saturating_sub(info.width() + 3);
    if room < 4 {
        return info;
    }
    format!("{} · {info}", truncate(artist, room))
}

pub fn playlist_info(p: &Playlist, length: Option<Duration>) -> String {
    let count = track_count_label(p.track_count);
    match length {
        Some(d) if !d.is_zero() => format!("{count} · {}", fmt_length(d)),
        _ => count,
    }
}

/// Shuffle and repeat beside the volume: green when on, dim when off, and
/// repeat-one carries a subscript 1. Text symbols rather than emoji
/// (🔀 🔁 🔂), since emoji draw in their own colours and can't be dimmed.
pub fn play_modes(p: &Player) -> Vec<Span<'static>> {
    let shuffle = Span::styled("⇄", if p.shuffle { theme::green() } else { theme::dim() });
    let repeat = match p.repeat {
        RepeatMode::Off => Span::styled("↻", theme::dim()),
        RepeatMode::Context => Span::styled("↻", theme::green()),
        RepeatMode::Track => Span::styled("↻₁", theme::green()),
    };
    vec![shuffle, Span::raw("  "), repeat]
}

pub fn release_type(r: &Release) -> &'static str {
    match r.kind {
        ReleaseKind::Album => "Album",
        ReleaseKind::Single if r.is_ep() => "EP",
        ReleaseKind::Single => "Single",
        ReleaseKind::Compilation => "Compilation",
    }
}

/// "12 albums", "3 EPs": a count only when exact, else the name. `None` unfiltered.
pub fn filter_label(page: ArtistShown) -> Option<String> {
    let (one, many, title) = match page.filter {
        ReleaseFilter::All => return None,
        ReleaseFilter::Albums => ("album", "albums", "Albums"),
        ReleaseFilter::Singles => ("single", "singles", "Singles"),
        ReleaseFilter::Eps => ("EP", "EPs", "EPs"),
        ReleaseFilter::Compilations => ("compilation", "compilations", "Compilations"),
    };
    let count = page.shown().filter(|list| !(list.loading && list.items.is_empty())).and_then(|list| {
        if page.fully_loaded() {
            Some(page.choices().len() as u32)
        } else if page.source().is_some()
            && page.total_known()
            && matches!(page.filter, ReleaseFilter::Albums | ReleaseFilter::Compilations)
        {
            // The all-releases total counts every kind.
            Some(list.total)
        } else {
            None
        }
    });
    Some(match count {
        Some(n) => plural(n, one, many),
        None => title.to_string(),
    })
}

pub fn empty_filter_label(filter: ReleaseFilter) -> &'static str {
    match filter {
        ReleaseFilter::All => "No releases",
        ReleaseFilter::Albums => "No albums",
        ReleaseFilter::Singles => "No singles",
        ReleaseFilter::Eps => "No EPs",
        ReleaseFilter::Compilations => "No compilations",
    }
}
