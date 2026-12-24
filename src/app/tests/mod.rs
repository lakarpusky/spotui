//! Reducer behaviour, grouped by feature. Every test drives the core through
//! `reduce` (an `Action` in; the new state and the `Effect`s, i.e. the API
//! calls, out), so they double as the call-budget spec. Shared fixtures here.

use std::time::{Duration, Instant};

use crate::app::action::{Action, Effect};
use crate::app::model::{self, Connection, Loadable, Playlist, RepeatMode, Track};
use crate::app::ports::{LengthPage, Page};
use crate::app::reducer::reduce;
use crate::app::state::{AppState, ArtistPage, Deck, LibraryMode, Overlay, Paged, Pane, View};

mod artist_page;
mod background;
mod commands;
mod edits;
mod errors;
mod go;
mod library;
mod playback;
mod resume;
mod search;
mod settings;
mod sort;

const CTX: &str = "spotify:playlist:ctx";

fn track(i: usize) -> Track {
    Track {
        uri: format!("spotify:track:{i}"),
        title: format!("t{i}"),
        artists: vec![],
        artist_uri: None,
        album: String::new(),
        album_uri: None,
        duration: Duration::from_secs(180),
        cover_url: None,
        playable: true,
    }
}

fn page<T>(items: Vec<T>, total: u32) -> Page<T> {
    Page { items, offset: 0, total, skipped: 0 }
}

/// `loaded` tracks of `total` in CTX, shown and queued, playing index
/// `playing`, paused at 0s.
fn state_with(loaded: usize, total: u32, playing: usize) -> AppState {
    let mut s = AppState::new();
    s.active_context = Some(CTX.into());
    s.tracks.absorb(page((0..loaded).map(track).collect(), total));
    s.playing_context = Some(CTX.into());
    s.play_queue.absorb(page((0..loaded).map(track).collect(), total));
    s.play_queue.selected = playing;
    s.playback.track = Some(track(playing));
    s.deck = Deck::Loaded;
    s
}

fn played(effects: &[Effect]) -> Option<&str> {
    effects.iter().find_map(|e| match e {
        Effect::Play { track, .. } => Some(track.as_str()),
        _ => None,
    })
}

fn fetched_tracks_at(effects: &[Effect]) -> Option<u32> {
    effects.iter().find_map(|e| match e {
        Effect::FetchTracks { offset, .. } => Some(*offset),
        _ => None,
    })
}

fn playlist(uri: &str) -> Playlist {
    Playlist { uri: uri.into(), name: String::new(), track_count: 0, owned: true, version: None }
}

fn artist(uri: &str) -> model::Artist {
    model::Artist { uri: uri.into(), name: "X".into() }
}

fn open(s: &mut AppState, index: usize) -> Vec<Effect> {
    s.focus = Pane::Library;
    s.playlists.selected = index;
    reduce(s, Action::ActivateSelection)
}

fn load(s: &mut AppState, uri: &str, n: usize) {
    reduce(s, Action::LoadedTracks(uri.into(), page((0..n).map(track).collect(), n as u32)));
}

const ARTIST: &str = "spotify:artist:x";

fn song_ends(s: &mut AppState) -> Vec<Effect> {
    let uri = s.playback.track.as_ref().expect("a song").uri.clone();
    reduce(s, Action::TrackEnded(uri))
}

/// The cursor rests: a page request queued by moving goes out on this Tick.
fn settle(s: &mut AppState) -> Vec<Effect> {
    if let Some((due, _)) = &mut s.page_due {
        *due = Instant::now() - Duration::from_millis(1);
    }
    reduce(s, Action::Tick)
}

/// Type `:<line>` and press Enter.
fn command(s: &mut AppState, line: &str) -> Vec<Effect> {
    reduce(s, Action::OpenCommand);
    for c in line.chars() {
        reduce(s, Action::CommandInput(c));
    }
    reduce(s, Action::SubmitCommand)
}

fn page_at<T>(items: Vec<T>, total: u32, offset: u32) -> Page<T> {
    Page { items, offset, total, skipped: 0 }
}
