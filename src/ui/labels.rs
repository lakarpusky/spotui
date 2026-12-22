//! The words the panes show for a piece of state: list titles, counts,
//! release types, play modes. Kept apart from drawing so the rules behind
//! them (pluralising, EPs, what's known yet) can be read and tested alone.

use std::time::Duration;

use ratatui::text::Span;
use unicode_width::UnicodeWidthStr;

use super::text::{fmt_length, plural, truncate};
use super::theme;
use crate::app::model::{Release, ReleaseKind};
use crate::app::AppState;

/// Where the list sits in the trail: "Artist › Album" when opened from an
/// artist page, otherwise the list's name, or "TRACKS".
pub fn list_name(state: &AppState) -> String {
    if state.active_context.as_deref() == Some("spotui:search") {
        return match &state.search_query {
            Some(q) => format!("SEARCH RESULTS · “{q}”"),
            None => "SEARCH RESULTS".into(),
        };
    }
    let Some(page) = state.back.last().and_then(|a| state.artist_pages.get(a)) else {
        return state.active_context.as_deref().and_then(|c| state.context_name(c)).unwrap_or_else(|| "TRACKS".into());
    };
    let artist = if page.name.is_empty() { "Artist" } else { page.name.as_str() };
    let ctx = state.active_context.as_deref();
    let leaf = page.releases.items.iter().find(|r| Some(r.uri.as_str()) == ctx).map(|r| r.name.as_str()).unwrap_or("TRACKS");
    format!("{artist} › {leaf}")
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

pub fn playlist_info(p: &crate::app::model::Playlist, length: Option<Duration>) -> String {
    let count = track_count_label(p.track_count);
    match length {
        Some(d) if !d.is_zero() => format!("{count} · {}", fmt_length(d)),
        _ => count,
    }
}

/// Shuffle and repeat beside the volume: green when on, dim when off, and
/// repeat-one carries a subscript 1. Text symbols rather than emoji
/// (🔀 🔁 🔂), since emoji draw in their own colours and can't be dimmed.
pub fn play_modes(p: &crate::app::model::Playback) -> Vec<Span<'static>> {
    use crate::app::model::RepeatMode;
    let shuffle = Span::styled("⇄", if p.shuffle { theme::green() } else { theme::dim() });
    let repeat = match p.repeat {
        RepeatMode::Off => Span::styled("↻ ", theme::dim()),
        RepeatMode::Context => Span::styled("↻ ", theme::green()),
        RepeatMode::Track => Span::styled("↻₁", theme::green()),
    };
    vec![shuffle, Span::raw("  "), repeat, Span::raw("   ")]
}

pub fn section_title(kind: ReleaseKind) -> &'static str {
    match kind {
        ReleaseKind::Album => "Albums",
        ReleaseKind::Single => "Singles & EPs",
        ReleaseKind::Compilation => "Compilations",
    }
}

/// "Album", "Single", "EP" or "Compilation". Spotify files EPs as singles;
/// by its own rule a release of 4 or more tracks is an EP.
pub fn release_type(r: &Release) -> &'static str {
    match r.kind {
        ReleaseKind::Album => "Album",
        ReleaseKind::Single if r.track_count >= 4 => "EP",
        ReleaseKind::Single => "Single",
        ReleaseKind::Compilation => "Compilation",
    }
}
