//! Whole-screen checks: draw the state and read the text back.

use super::{screen, screen_sized};
use crate::app::model::{Cover, Loadable, Release, ReleaseKind, SearchCategory, SearchResults, Track};
use crate::app::ports::Page;
use crate::app::settings::{SettingsPage, ViewMode};
use crate::app::state::{ArtistPage, Overlay, Pane, View};
use crate::app::{reduce, Action, AppState};

#[test]
fn a_removal_waiting_for_enter_shows_its_prompt_over_anything_else() {
    let mut s = AppState::new();
    s.overlay = Overlay::Command { input: "remove trip".into() };
    s.confirm = Some(("p".into(), "Press Enter again".into()));
    s.last_error = Some("Spotify said no".into());
    let out = screen(&s);
    assert!(out.contains("⚠ Press Enter again") && out.contains("remove trip") && !out.contains("said no"), "{out}");
}

/// Drawing outside the screen is a crash, and any size can happen while resizing.
#[test]
fn every_terminal_size_draws() {
    let mut views: Vec<AppState> = (0..7).map(|_| AppState::new()).collect();
    views[1].view = View::Artist(ArtistPage::new("spotify:artist:x".into(), "x".into()));
    views[2].view = View::Settings(SettingsPage { selected: 0, artist: None });
    reduce(&mut views[3], Action::OpenSearch);
    reduce(&mut views[4], Action::OpenCommand);
    views[5].last_error = Some("a long message that has to wrap over a few lines".into());
    views[6].keys_open = true;
    // A narrow window shows the library alone, with the player in it.
    views[0].focus = Pane::Library;
    views.extend(with_everything_loaded());
    for view in &views {
        for width in [0, 1, 2, 3, 20, 27, 28, 29, 50, 59, 60, 80] {
            (0..9).for_each(|height| drop(screen_sized(view, width, height)));
        }
    }
}

/// A list, an artist page and search results, each with a song playing and its cover.
fn with_everything_loaded() -> Vec<AppState> {
    let url = Some("cover".to_string());
    let song = Track {
        uri: "spotify:track:1".into(),
        title: "A title that is wide: 夜に駆ける".into(),
        artists: vec!["Artist".into()],
        artist_uri: None,
        album: "Album".into(),
        album_uri: None,
        duration: std::time::Duration::from_secs(180),
        cover_url: url.clone(),
        playable: true,
    };
    let release = Release {
        uri: "spotify:album:1".into(),
        name: "Album".into(),
        kind: ReleaseKind::Album,
        year: Some(2020),
        track_count: 9,
        cover_url: url,
    };
    let mut views: Vec<AppState> = (0..4).map(|_| AppState::new()).collect();
    for s in &mut views {
        s.tracks.absorb(Page { items: vec![song.clone(); 30], offset: 0, total: 30, skipped: 0 });
        s.tracks.selected = 29;
        s.playback.track = Some(song.clone());
        s.playing_name = Some("Liked Songs".into());
        s.queue = vec![song.clone()];
        s.cover_cache.insert("cover".into(), Cover { side: 1, pixels: vec![(1, 2, 3)], from_disk: false });
    }
    let mut page = ArtistPage::new("spotify:artist:x".into(), "x".into());
    let releases = vec![release; 30];
    page.add_releases(None, Page { items: releases.clone(), offset: 0, total: 30, skipped: 0 });
    page.selected = 29;
    views[1].view = View::Artist(page);
    views[2].overlay = Overlay::Search {
        query: "a".into(),
        category: SearchCategory::Songs,
        results: Loadable::Loaded(SearchResults::Tracks(vec![song; 30])),
        selected: 29,
        total: 99,
        fetched: 30,
        loading_more: true,
    };
    views[3].confirm = Some(("p".into(), "Press Enter again to delete it, or Esc to cancel.".into()));
    // The other layout of each: compact songs, and an artist page as a list.
    let mut compact = AppState::new();
    compact.tracks.absorb(Page { items: views[0].tracks.items.clone(), offset: 0, total: 30, skipped: 0 });
    compact.track_view = ViewMode::Compact;
    compact.album_column = false;
    compact.time_column = false;
    let mut rows = AppState::new();
    let mut page = ArtistPage::new("spotify:artist:x".into(), "x".into());
    page.add_releases(None, Page { items: releases, offset: 0, total: 30, skipped: 0 });
    page.selected = 29;
    rows.view = View::Artist(page);
    rows.artist_view = ViewMode::List;
    views.extend([compact, rows]);
    views
}
