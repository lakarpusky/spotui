//! The artist page: one release call per open, the card grid, Enter/Ctrl+Enter/Esc,
//! and the `:albums`-style filters.

use super::*;

pub(super) fn release(id: &str, kind: model::ReleaseKind) -> model::Release {
    model::Release {
        uri: format!("spotify:album:{id}"),
        name: id.into(),
        kind,
        year: Some(2020),
        track_count: 10,
        cover_url: None,
    }
}

fn api_calls(fx: &[Effect]) -> Vec<&Effect> {
    fx.iter().filter(|e| !matches!(e, Effect::FetchCover { .. })).collect()
}

/// Open the library's artist ARTIST (named "X").
fn open_from_library(s: &mut AppState) -> Vec<Effect> {
    if s.artists.items.is_empty() {
        s.artists.absorb(page(vec![artist(ARTIST)], 1));
    }
    s.lib_mode = LibraryMode::Artists;
    s.focus = Pane::Library;
    reduce(s, Action::ActivateSelection)
}

/// Leave the artist page for a playlist.
fn open_a_playlist(s: &mut AppState) {
    if s.playlists.items.is_empty() {
        s.playlists.absorb(page(vec![playlist("spotify:playlist:p")], 1));
    }
    s.lib_mode = LibraryMode::Playlists;
    s.focus = Pane::Library;
    reduce(s, Action::ActivateSelection);
}

/// An artist page opened from the library, with `releases` of `total` loaded.
pub(super) fn on_artist_page(releases: Vec<model::Release>, total: u32) -> AppState {
    let mut s = AppState::new();
    open_from_library(&mut s);
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), None, page(releases, total)));
    s
}

fn artist_page(s: &AppState) -> &ArtistPage {
    match &s.view {
        View::Artist(p) => p,
        _ => panic!("not on an artist page"),
    }
}

#[test]
fn covers_load_three_at_a_time_nearest_the_cursor_first() {
    let covered = |i: usize| {
        let plain = release(&format!("r{i}"), model::ReleaseKind::Album);
        model::Release { cover_url: Some(format!("c{i}")), ..plain }
    };
    let asked = |fx: &[Effect]| -> Vec<String> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::FetchCover { url } => Some(url.clone()),
                _ => None,
            })
            .collect()
    };
    let cover = |from_disk| Some(model::Cover { side: 1, pixels: vec![(0, 0, 0)], from_disk });
    let mut s = AppState::new();
    open_from_library(&mut s);
    let all = page((0..10).map(covered).collect(), 10);
    let fx = reduce(&mut s, Action::LoadedReleases(ARTIST.into(), None, all));
    assert_eq!(asked(&fx), ["c0", "c1", "c2"]);
    reduce(&mut s, Action::MoveSelection(8));
    for url in ["c0", "c1"] {
        assert!(asked(&reduce(&mut s, Action::LoadedCover(url.into(), cover(true)))).is_empty(), "one batch at a time");
    }
    let fx = reduce(&mut s, Action::LoadedCover("c2".into(), cover(true)));
    assert_eq!(asked(&fx), ["c8", "c7", "c9"], "from disk: at once, around where the cursor is now");

    reduce(&mut s, Action::LoadedCover("c8".into(), None));
    reduce(&mut s, Action::LoadedCover("c7".into(), cover(false)));
    let fx = reduce(&mut s, Action::LoadedCover("c9".into(), cover(false)));
    assert!(asked(&fx).is_empty(), "downloaded: a rest first");
    s.cover_due = Some(std::time::Instant::now());
    assert_eq!(asked(&reduce(&mut s, Action::Tick)), ["c6", "c5", "c4"], "the failed one isn't asked again");
}

#[test]
fn opening_an_artist_costs_one_release_call_and_no_profile_call() {
    let mut s = AppState::new();
    let fx = open_from_library(&mut s);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 0, .. }]), "{fx:?}");
    assert_eq!(artist_page(&s).name, "X", "name from the library row");
    assert!(open_from_library(&mut s).is_empty(), "still loading: no second call");
}

#[test]
fn an_artist_from_search_takes_its_name_from_the_result() {
    let mut s = AppState::new();
    s.overlay = Overlay::Search {
        category: model::SearchCategory::Artists,
        query: "x".into(),
        results: Loadable::Loaded(model::SearchResults::Artists(vec![artist(ARTIST)])),
        selected: 0,
        total: 1,
        fetched: 1,
        loading_more: false,
    };
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(s.overlay, Overlay::None));
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchReleases { .. }, Effect::CheckSaved { uri }] if uri == ARTIST),
        "{fx:?}"
    );
    assert_eq!(artist_page(&s).name, "X");
}

#[test]
fn an_artist_not_in_the_loaded_list_is_checked_once_for_its_mark() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    s.artists = Default::default();
    reduce(&mut s, Action::ActivateSelection);
    let fx = reduce(&mut s, Action::Back);
    assert!(matches!(fx[..], [Effect::CheckSaved { .. }]), "{fx:?}");
    reduce(&mut s, Action::CheckedSaved(ARTIST.into(), Some(true)));
    assert!(s.in_library(ARTIST));
    reduce(&mut s, Action::ActivateSelection);
    assert!(reduce(&mut s, Action::Back).is_empty(), "known: 0 calls");
}

#[test]
fn a_revisited_artist_costs_nothing_until_its_releases_are_a_day_old() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    open_a_playlist(&mut s);
    assert!(api_calls(&open_from_library(&mut s)).is_empty());

    open_a_playlist(&mut s);
    s.artist_pages.get_mut(ARTIST).unwrap().age(Duration::from_secs(25 * 60 * 60));
    let fx = open_from_library(&mut s);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 0, .. }]), "{fx:?}");
    assert_eq!(artist_page(&s).releases.items.len(), 1, "shown while refreshing");
}

#[test]
fn releases_list_albums_then_singles_then_compilations() {
    use model::ReleaseKind::*;
    let s = on_artist_page(
        vec![release("c1", Compilation), release("a1", Album), release("s1", Single), release("a2", Album)],
        4,
    );
    assert_eq!(artist_page(&s).choices(), [1, 3, 2, 0]);
}

#[test]
fn the_artist_grid_moves_by_rows_keeping_the_column() {
    // Seven releases, three per row: [0 1 2] [3 4 5] [6].
    let items = (0..7).map(|i| release(&format!("r{i}"), model::ReleaseKind::Album)).collect();
    let mut s = on_artist_page(items, 7);
    reduce(&mut s, Action::ArtistColumns(3));
    let at = |s: &AppState| artist_page(s).selected;

    reduce(&mut s, Action::MoveAcross(2));
    assert_eq!(at(&s), 2);
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(at(&s), 5, "same column, next row");
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(at(&s), 6, "a short last row takes its last card");
    reduce(&mut s, Action::MoveSelection(-2));
    assert_eq!(at(&s), 0);
    reduce(&mut s, Action::MoveSelection(-1));
    assert_eq!(at(&s), 6, "fully loaded: wraps to the last row");
}

#[test]
fn more_releases_load_from_the_grids_last_row() {
    let first = (0..10).map(|i| release(&format!("a{i}"), model::ReleaseKind::Album)).collect();
    let mut s = on_artist_page(first, 25);
    reduce(&mut s, Action::ArtistColumns(4));
    // Rows [0..4] [4..8] [8 9]: the second row is still clear of the end.
    reduce(&mut s, Action::MoveSelection(1));
    assert!(api_calls(&settle(&mut s)).is_empty());
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 10, .. }]), "{fx:?}");
}

#[test]
fn releases_page_in_ten_at_a_time_three_from_the_end() {
    let first = (0..10).map(|i| release(&format!("a{i}"), model::ReleaseKind::Album)).collect();
    let mut s = on_artist_page(first, 25);
    reduce(&mut s, Action::MoveSelection(6));
    let fx = settle(&mut s);
    assert!(api_calls(&fx).is_empty(), "four from the end: {fx:?}");
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 10, .. }]), "{fx:?}");
    reduce(&mut s, Action::MoveSelection(1));
    assert!(api_calls(&settle(&mut s)).is_empty(), "one page at a time");
}

#[test]
fn enter_on_an_album_opens_it_and_esc_returns_to_the_artist() {
    let a1 = "spotify:album:a1";
    let mut s =
        on_artist_page(vec![release("a0", model::ReleaseKind::Album), release("a1", model::ReleaseKind::Album)], 2);
    reduce(&mut s, Action::MoveSelection(1));
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(s.view, View::Tracks));
    assert_eq!(s.active_context.as_deref(), Some(a1));
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchTracks { context, offset: 0 }, Effect::CheckSaved { uri }] if context == a1 && uri == a1),
        "{fx:?}"
    );
    assert!(s.playing_context.is_none(), "opening doesn't play");

    // Esc: the page from memory, cursor where it was, no call.
    let fx = reduce(&mut s, Action::Back);
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(artist_page(&s).selected, 1);
    assert!(reduce(&mut s, Action::Back).is_empty(), "nothing further back");
}

#[test]
fn an_album_opened_again_comes_from_memory() {
    let a1 = "spotify:album:a1";
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
    reduce(&mut s, Action::Back);
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(api_calls(&fx).is_empty(), "{fx:?}");
    assert_eq!(s.tracks.items.len(), 3);
}

#[test]
fn g_to_an_album_played_from_an_artist_page_keeps_esc_back_to_it() {
    let artist = "spotify:artist:x";
    let a1 = "spotify:album:a1";
    // Opened, played, then left for another list.
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
    reduce(&mut s, Action::ActivateSelection);
    open_a_playlist(&mut s);
    reduce(&mut s, Action::GoToPlaying);
    assert_eq!(s.active_context.as_deref(), Some(a1));
    assert!(api_calls(&reduce(&mut s, Action::Back)).is_empty());
    assert!(matches!(&s.view, View::Artist(p) if p.uri == artist));

    // Back, another album opened, then g.
    let mut s =
        on_artist_page(vec![release("a1", model::ReleaseKind::Album), release("a2", model::ReleaseKind::Album)], 2);
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::Back);
    reduce(&mut s, Action::MoveSelection(1));
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::GoToPlaying);
    assert_eq!(s.active_context.as_deref(), Some(a1));
    assert_eq!(s.back, [artist.to_string()]);
    reduce(&mut s, Action::Back);
    assert!(matches!(&s.view, View::Artist(p) if p.uri == artist));
    assert_eq!(artist_page(&s).selected, 0, "on the playing album's card");

    // The playing album opened again from elsewhere, then g: back in context.
    s.albums.absorb(page(
        vec![model::Album {
            uri: a1.into(),
            name: "a1".into(),
            artist: "X".into(),
            cover_url: None,
            track_count: Some(3),
        }],
        1,
    ));
    s.lib_mode = LibraryMode::Albums;
    s.focus = Pane::Library;
    reduce(&mut s, Action::ActivateSelection);
    assert!(s.back.is_empty());
    reduce(&mut s, Action::GoToPlaying);
    assert_eq!(s.back, [artist.to_string()]);

    // Ctrl+Enter, the reply arriving after leaving the page.
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    reduce(&mut s, Action::PlaySelection);
    open_a_playlist(&mut s);
    reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
    reduce(&mut s, Action::GoToPlaying);
    reduce(&mut s, Action::Back);
    assert!(matches!(&s.view, View::Artist(p) if p.uri == artist));
}

#[test]
fn a_release_read_under_a_filter_keeps_its_name() {
    use model::ReleaseKind::*;
    let c1 = "spotify:album:c1";
    let mut s = on_artist_page(albums(0..2), 20);
    command(&mut s, "comp");
    group_page(&mut s, Compilation, vec![release("c1", Compilation)]);
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::LoadedTracks(c1.into(), page((1..4).map(track).collect(), 3)));
    reduce(&mut s, Action::ActivateSelection);
    assert_eq!(s.playing_name.as_deref(), Some("c1"));
}

#[test]
fn the_artist_page_g_returns_to_is_kept_in_memory() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    reduce(&mut s, Action::PlaySelection);
    reduce(&mut s, Action::LoadedTracks("spotify:album:a1".into(), page(vec![track(1)], 1)));
    // Sixteen other artists visited since.
    for n in 0..16 {
        let uri = format!("spotify:artist:o{n}");
        s.artists.absorb(page(vec![artist(&uri)], s.artists.items.len() as u32 + 1));
        s.artists.selected = s.artists.items.len() - 1;
        s.focus = Pane::Library;
        reduce(&mut s, Action::ActivateSelection);
        reduce(
            &mut s,
            Action::LoadedReleases(
                uri.clone(),
                None,
                page(vec![release(&format!("o{n}"), model::ReleaseKind::Album)], 1),
            ),
        );
    }
    open_a_playlist(&mut s);
    reduce(&mut s, Action::GoToPlaying);
    assert!(s.artist_pages.contains_key(ARTIST));
    assert!(api_calls(&reduce(&mut s, Action::Back)).is_empty(), "from memory");
}

#[test]
fn ctrl_enter_on_an_album_plays_it_from_track_1_in_place() {
    let a1 = "spotify:album:a1";
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    let fx = reduce(&mut s, Action::PlaySelection);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchTracks { context, offset: 0 }] if context == a1), "{fx:?}");
    assert!(reduce(&mut s, Action::PlaySelection).is_empty(), "already on its way");

    let fx = reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
    assert_eq!(played(&fx), Some("spotify:track:1"));
    assert_eq!(s.playing_context.as_deref(), Some(a1));
    assert_eq!(s.play_queue.items.len(), 3);
    assert_eq!(s.playing_name.as_deref(), Some("a1"));
    assert!(matches!(s.view, View::Artist(_)), "stays on the artist page");

    // Again: from the track cache, no call.
    let fx = reduce(&mut s, Action::PlaySelection);
    assert!(!fx.iter().any(|e| matches!(e, Effect::FetchTracks { .. })), "{fx:?}");
    assert_eq!(played(&fx), Some("spotify:track:1"));
}

#[test]
fn opening_an_album_on_its_way_to_play_sends_no_second_call() {
    let a1 = "spotify:album:a1";
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    reduce(&mut s, Action::PlaySelection);
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(!fx.iter().any(|e| matches!(e, Effect::FetchTracks { .. })), "{fx:?}");
    let fx = reduce(&mut s, Action::LoadedTracks(a1.into(), page((1..4).map(track).collect(), 3)));
    assert_eq!(played(&fx), Some("spotify:track:1"));
    assert_eq!(s.tracks.items.len(), 3, "the same reply fills the open album");
}

#[test]
fn an_album_opened_is_checked_once_for_its_mark() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    let fx = reduce(&mut s, Action::ActivateSelection);
    let checks = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::CheckSaved { .. })).count();
    assert_eq!(checks(&fx), 1, "{fx:?}");
    reduce(&mut s, Action::Back);
    assert_eq!(checks(&reduce(&mut s, Action::ActivateSelection)), 0, "still on its way");

    reduce(&mut s, Action::CheckedSaved("spotify:album:a1".into(), Some(true)));
    assert!(s.in_library("spotify:album:a1"));
    reduce(&mut s, Action::Back);
    assert_eq!(checks(&reduce(&mut s, Action::ActivateSelection)), 0, "known: 0 calls");
}

#[test]
fn an_album_in_the_loaded_albums_list_needs_no_check() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    let other = model::Album {
        uri: "spotify:album:b".into(),
        name: "B".into(),
        artist: String::new(),
        cover_url: None,
        track_count: None,
    };
    s.albums.absorb(page(vec![other], 1));
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(!fx.iter().any(|e| matches!(e, Effect::CheckSaved { .. })), "every saved album is here: {fx:?}");
    assert!(!s.in_library("spotify:album:a1"));
}

#[test]
fn a_newer_pick_replaces_the_album_still_loading() {
    let mut s =
        on_artist_page(vec![release("a1", model::ReleaseKind::Album), release("a2", model::ReleaseKind::Album)], 2);
    reduce(&mut s, Action::PlaySelection);
    reduce(&mut s, Action::MoveSelection(1));
    reduce(&mut s, Action::PlaySelection);
    let late = reduce(&mut s, Action::LoadedTracks("spotify:album:a1".into(), page(vec![track(1)], 1)));
    assert_eq!(played(&late), None, "the older pick doesn't play");
    let fx = reduce(&mut s, Action::LoadedTracks("spotify:album:a2".into(), page(vec![track(5)], 1)));
    assert_eq!(played(&fx), Some("spotify:track:5"));
}

#[test]
fn a_failed_album_load_plays_nothing_later() {
    let a1 = "spotify:album:a1";
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    reduce(&mut s, Action::PlaySelection);
    let sent = Effect::FetchTracks { context: a1.into(), offset: 0 };
    reduce(&mut s, Action::PortFailed(sent, "Spotify has paused loading albums".into()));
    assert_eq!(played(&reduce(&mut s, Action::LoadedTracks(a1.into(), page(vec![track(1)], 1)))), None);
}

#[test]
fn the_release_count_fills_the_artist_row() {
    let s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 21);
    assert_eq!(s.release_totals.get(ARTIST), Some(&21));
}

#[test]
fn artist_rows_fill_from_disk_without_calls_and_keep_fresher_info() {
    let mut s = AppState::new();
    s.release_totals.put("spotify:artist:known", 3);
    let fx = reduce(
        &mut s,
        Action::LoadedArtists(page(vec![artist("spotify:artist:known"), artist("spotify:artist:new")], 2)),
    );
    // Only a disk peek, and only for rows without info.
    assert!(
        matches!(&fx[..], [Effect::PeekReleases { uris }] if uris == &["spotify:artist:new".to_string()]),
        "{fx:?}"
    );
    reduce(&mut s, Action::PeekedReleases(vec![("spotify:artist:new".into(), 1), ("spotify:artist:known".into(), 9)]));
    assert_eq!(s.release_totals.get("spotify:artist:new"), Some(&1));
    assert_eq!(s.release_totals.get("spotify:artist:known"), Some(&3), "not overwritten");
}

fn group_page(s: &mut AppState, kind: model::ReleaseKind, releases: Vec<model::Release>) {
    let total = releases.len() as u32;
    reduce(s, Action::LoadedReleases(ARTIST.into(), Some(kind), page(releases, total)));
}

#[test]
fn an_unreadable_release_is_counted_but_never_shown() {
    use model::ReleaseKind::*;
    let rows = vec![release("a", Album), model::Release::unreadable(Single)];
    let mut s = on_artist_page(rows, 30);
    assert_eq!(artist_page(&s).choices(), [0]);
    // Nor does it count as a single already here: its group is read.
    let fx = command(&mut s, "singles");
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: Some(Single), .. }]), "{fx:?}");
}

#[test]
fn with_every_release_loaded_filters_cost_nothing() {
    use model::ReleaseKind::*;
    let one = model::Release { track_count: 1, ..release("one", Single) };
    let ep = model::Release { track_count: 5, ..release("ep", Single) };
    let mut s = on_artist_page(vec![release("a1", Album), one, ep, release("c1", Compilation)], 4);
    for (word, shown) in [
        ("Albums", vec![0]),
        ("single", vec![1]),
        ("eps", vec![2]),
        ("compilation", vec![3]),
        ("all", vec![0, 1, 2, 3]),
        ("comp", vec![3]),
    ] {
        let fx = command(&mut s, word);
        assert!(api_calls(&fx).is_empty(), ":{word} filters what's loaded: {fx:?}");
        assert_eq!(artist_page(&s).choices(), shown, ":{word}");
    }
}

#[test]
fn a_filter_shows_what_is_loaded_and_scrolling_reads_more() {
    use model::ReleaseKind::*;
    // 3 of 25 loaded, two of them albums.
    let mut s = on_artist_page(vec![release("a1", Album), release("a2", Album), release("a3", Album)], 25);
    assert!(api_calls(&command(&mut s, "albums")).is_empty(), "the albums loaded show: no call");
    assert_eq!(artist_page(&s).choices().len(), 3);

    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: Some(Album), offset: 3, .. }]),
        "more albums, from where the loaded ones end: {fx:?}"
    );

    // The group's reply carries its exact total: 4 albums, all in.
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), Some(Album), page_at(vec![release("a4", Album)], 4, 3)));
    assert_eq!(artist_page(&s).choices().len(), 4);
    for _ in 0..3 {
        reduce(&mut s, Action::MoveSelection(1));
        assert!(api_calls(&settle(&mut s)).is_empty(), "no more albums to ask for");
    }
}

#[test]
fn albums_ending_on_a_page_edge_cost_no_extra_call() {
    use model::ReleaseKind::*;
    // 10 albums loaded and they are all of them, but nothing has said so yet.
    let albums = (0..10).map(|i| release(&format!("a{i}"), Album)).collect();
    let mut s = on_artist_page(albums, 25);
    command(&mut s, "albums");
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::MoveSelection(9));
    let fx = settle(&mut s);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: Some(Album), offset: 10, .. }]), "{fx:?}");
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), Some(Album), page_at(vec![], 10, 10)));
    reduce(&mut s, Action::MoveSelection(1));
    assert!(api_calls(&settle(&mut s)).is_empty(), "that one call said 10 albums in all");
}

#[test]
fn a_failed_read_on_leaves_more_to_ask_for() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(vec![release("a1", Album), release("a2", Album)], 25);
    command(&mut s, "albums");
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::MoveSelection(1));
    let sent = settle(&mut s).into_iter().find(|e| matches!(e, Effect::FetchReleases { .. })).expect("reads on");
    reduce(&mut s, Action::PortFailed(sent, "offline".into()));
    assert!(!artist_page(&s).fully_loaded(), "a failure isn't the end of the albums");
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: Some(Album), offset: 2, .. }]),
        "↓ tries again {fx:?}"
    );
}

#[test]
fn a_failed_filter_doesnt_make_the_other_list_load_twice() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(vec![release("a1", Album), release("a2", Album)], 25);
    let filter = command(&mut s, "compilations").remove(0);
    command(&mut s, "all");
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(api_calls(&settle(&mut s)).len(), 1);
    reduce(&mut s, Action::PortFailed(filter, "offline".into()));
    reduce(&mut s, Action::MoveSelection(1));
    assert!(api_calls(&settle(&mut s)).is_empty(), "that page is still on its way");
}

#[test]
fn a_kind_is_all_in_once_a_later_kind_is_loaded() {
    use model::ReleaseKind::*;
    // Spotify lists albums, then singles, then compilations.
    let mut s = on_artist_page(vec![release("a1", Album), release("s1", Single)], 25);
    command(&mut s, "albums");
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::MoveSelection(1));
    assert!(api_calls(&settle(&mut s)).is_empty(), "a single is loaded, so every album is");
    assert!(artist_page(&s).fully_loaded());
}

#[test]
fn a_filter_with_nothing_loaded_of_its_kind_reads_its_group_once() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(vec![release("a1", Album), release("a2", Album)], 25);
    let fx = command(&mut s, "compilations");
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: Some(Compilation), offset: 0, .. }]),
        "{fx:?}"
    );
    group_page(&mut s, Compilation, vec![release("c1", Compilation)]);
    assert_eq!(artist_page(&s).choices().len(), 1);

    assert!(api_calls(&command(&mut s, "all")).is_empty());
    assert!(api_calls(&command(&mut s, "compilations")).is_empty(), "read a moment ago");
}

#[test]
fn a_filter_on_releases_past_their_ttl_refreshes_them() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(vec![release("a1", Album)], 25);
    if let View::Artist(page) = &mut s.view {
        page.age(Duration::from_secs(25 * 60 * 60));
    }
    let fx = command(&mut s, "albums");
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: None, offset: 0, .. }]),
        "stale: the list it reads is fetched again {fx:?}"
    );
    assert_eq!(artist_page(&s).choices().len(), 1, "what's here shows meanwhile");
}

#[test]
fn a_filter_picked_while_the_page_loads_waits_for_its_first_page() {
    use model::ReleaseKind::*;
    // The first page holds some albums: they show, no call.
    let mut s = AppState::new();
    open_from_library(&mut s);
    assert!(api_calls(&command(&mut s, "albums")).is_empty(), "waits for the page on its way");
    let fx = reduce(&mut s, Action::LoadedReleases(ARTIST.into(), None, page(vec![release("a1", Album)], 25)));
    assert!(api_calls(&fx).is_empty(), "{fx:?}");

    // It holds none of the filter's kind: the group is read once it's in.
    let mut s = AppState::new();
    open_from_library(&mut s);
    command(&mut s, "compilations");
    let fx = reduce(&mut s, Action::LoadedReleases(ARTIST.into(), None, page(vec![release("a1", Album)], 25)));
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: Some(Compilation), offset: 0, .. }]),
        "{fx:?}"
    );
}

#[test]
fn singles_and_eps_share_one_call_and_split_by_track_count() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(vec![release("a1", Album)], 25);
    let fx = command(&mut s, "eps");
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: Some(Single), .. }]), "{fx:?}");
    let one = model::Release { track_count: 1, ..release("one", Single) };
    let ep = model::Release { track_count: 5, ..release("ep", Single) };
    group_page(&mut s, Single, vec![one, ep]);
    assert_eq!(artist_page(&s).choices(), [1], "the EP");

    assert!(api_calls(&command(&mut s, "singles")).is_empty(), "same group: no call");
    assert_eq!(artist_page(&s).choices(), [0], "the single");
}

#[test]
fn a_filter_with_no_match_yet_reads_on_only_when_asked() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(vec![release("a1", Album)], 25);
    command(&mut s, "eps");
    let singles: Vec<_> =
        (0..10).map(|i| model::Release { track_count: 1, ..release(&format!("s{i}"), Single) }).collect();
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), Some(Single), page(singles, 30)));
    assert!(artist_page(&s).choices().is_empty(), "no EPs among the first 10 singles");
    assert!(api_calls(&settle(&mut s)).is_empty(), "nothing loads on its own");

    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: Some(Single), offset: 10, .. }]),
        "↓ asks for the next singles: {fx:?}"
    );
}

#[test]
fn filters_work_only_on_the_artist_page() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    // An album opened from the artist is its track list, not the page.
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(s.view, View::Tracks));
    assert!(api_calls(&command(&mut s, "albums")).is_empty());
    assert!(s.last_error.is_some(), "says where filters work");

    open_a_playlist(&mut s);
    assert!(api_calls(&command(&mut s, "singles")).is_empty());
}

#[test]
fn esc_back_keeps_the_filter_and_a_fresh_open_resets_it() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(vec![release("a1", Album)], 1);
    command(&mut s, "albums");

    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::Back);
    assert_eq!(artist_page(&s).filter, crate::app::filter::ReleaseFilter::Albums, "Esc: as it was left");

    open_from_library(&mut s);
    assert_eq!(artist_page(&s).filter, crate::app::filter::ReleaseFilter::All, "opened anew: everything");
}

/// Albums `a0..a<n>` in order, as Spotify lists them.
fn albums(range: std::ops::Range<usize>) -> Vec<model::Release> {
    range.map(|i| release(&format!("a{i}"), model::ReleaseKind::Album)).collect()
}

#[test]
fn albums_read_under_a_filter_are_not_fetched_again_for_all() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(albums(0..3), 25);
    command(&mut s, "albums");
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::MoveSelection(2));
    settle(&mut s);
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), Some(Album), page_at(albums(3..6), 6, 3)));

    command(&mut s, "all");
    assert_eq!(artist_page(&s).choices().len(), 6, "the 3 albums read under :albums are here");
    reduce(&mut s, Action::MoveSelection(5));
    let fx = settle(&mut s);
    assert!(
        matches!(api_calls(&fx)[..], [Effect::FetchReleases { group: None, offset: 6, .. }]),
        "the next call reads past them: {fx:?}"
    );
}

#[test]
fn albums_read_under_all_show_under_the_filter() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(albums(0..3), 40);
    command(&mut s, "albums");
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    reduce(&mut s, Action::MoveSelection(2));
    settle(&mut s);
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), Some(Album), page_at(albums(3..4), 30, 3)));

    command(&mut s, "all");
    reduce(&mut s, Action::MoveSelection(3));
    settle(&mut s);
    reduce(&mut s, Action::LoadedReleases(ARTIST.into(), None, page_at(albums(4..14), 40, 4)));

    command(&mut s, "albums");
    assert_eq!(artist_page(&s).choices().len(), 14, "all 14 albums loaded, whichever list read them");
}

#[test]
fn a_name_filter_on_an_artist_page_works_with_type_filters_and_esc() {
    use model::ReleaseKind::*;
    let mut s = on_artist_page(vec![release("Live a", Album), release("b", Album), release("Live c", Single)], 3);
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    assert!(api_calls(&command(&mut s, "/live")).is_empty());
    assert_eq!(artist_page(&s).choices().len(), 2);
    command(&mut s, "albums");
    assert_eq!(artist_page(&s).choices().len(), 1, "both filters apply");

    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::Back);
    assert_eq!(artist_page(&s).name_filter, "live", "Esc: as it was left");
    open_from_library(&mut s);
    assert_eq!(artist_page(&s).name_filter, "", "opened anew: everything");
}

#[test]
fn a_name_filtered_artist_page_reads_more_only_from_its_last_match() {
    let mut s = on_artist_page(albums(0..10), 30);
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    assert!(api_calls(&command(&mut s, "/a1")).is_empty());
    assert!(api_calls(&settle(&mut s)).is_empty(), "nothing without a key");
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(matches!(api_calls(&fx)[..], [Effect::FetchReleases { offset: 10, .. }]), "{fx:?}");
}

#[test]
fn type_and_name_filter_in_one_command_or_each_alone() {
    use model::ReleaseKind::*;
    let single = model::Release { track_count: 1, ..release("live2", Single) };
    let mut s = on_artist_page(vec![release("live1", Album), release("b", Album), single], 3);
    let names = |s: &AppState| {
        let p = artist_page(s);
        p.choices().iter().map(|&i| p.shown().unwrap().items[i].name.clone()).collect::<Vec<_>>()
    };
    assert!(api_calls(&command(&mut s, "albums /live")).is_empty(), "all here: no call");
    assert_eq!(names(&s), ["live1"]);

    command(&mut s, "all");
    assert_eq!(names(&s), ["live1", "live2"], "the type alone keeps the name");
    reduce(&mut s, Action::FocusPane(Pane::Tracks));
    command(&mut s, "/");
    assert_eq!(names(&s), ["live1", "b", "live2"], "the name alone keeps the type");

    command(&mut s, "singles/live");
    assert_eq!(names(&s), ["live2"], "no space needed");
    command(&mut s, "albums /");
    assert_eq!(names(&s), ["live1", "b"], "type set, name cleared");
}

#[test]
fn a_combined_filter_misused_or_off_the_artist_page_changes_nothing() {
    let mut s = on_artist_page(vec![release("a1", model::ReleaseKind::Album)], 1);
    command(&mut s, "albums live");
    assert_eq!(s.last_error.as_deref(), Some("Usage: :albums or :albums /name"));
    assert_eq!(artist_page(&s).filter, crate::app::filter::ReleaseFilter::All);
    assert!(artist_page(&s).name_filter.is_empty());

    reduce(&mut s, Action::ActivateSelection);
    command(&mut s, "albums /x");
    assert_eq!(s.last_error.as_deref(), Some("Filters work on an artist page."));
    reduce(&mut s, Action::Back);
    assert!(artist_page(&s).name_filter.is_empty(), "not applied elsewhere");
}
