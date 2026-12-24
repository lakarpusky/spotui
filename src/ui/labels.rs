//! The words the panes show for a piece of state: list titles, counts,
//! release types, play modes. Kept apart from drawing so the rules behind
//! them (pluralising, EPs, what's known yet) can be read and tested alone.

use std::time::Duration;

use ratatui::text::Span;
use unicode_width::UnicodeWidthStr;

use super::text::{fmt_length, plural, truncate};
use super::theme;
use crate::app::filter::{ReleaseFilter, Sort, SortBy};
use crate::app::model::{Playback, Playlist, Release, ReleaseKind, RepeatMode};
use crate::app::state::ArtistPage;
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
    let ctx = state.active_context.as_deref();
    // ✓ on a saved album, as on a followed artist's page.
    let mark = match ctx {
        Some(c) if c.starts_with("spotify:album:") && state.in_library(c) => " ✓",
        _ => "",
    };
    let Some(page) = state.back.last().and_then(|a| state.artist_pages.get(a)) else {
        let name = ctx.and_then(|c| state.context_name(c)).unwrap_or_else(|| "TRACKS".into());
        return format!("{name}{mark}");
    };
    let artist = if page.name.is_empty() { "Artist" } else { page.name.as_str() };
    // A page restored from the last session has no releases until it's opened.
    let leaf = ctx
        .and_then(|c| page.release(c).map(|r| r.name.clone()).or_else(|| state.context_name(c)))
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
pub fn play_modes(p: &Playback) -> Vec<Span<'static>> {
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
pub fn filter_label(page: &ArtistPage) -> Option<String> {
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
