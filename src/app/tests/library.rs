//! Library lists and track lists: paging, cursor rules, the track cache.

use super::*;
use crate::app::action::Edit;

fn paged_tracks(loaded: usize, total: u32) -> AppState {
    let mut s = state_with(loaded, total, 0);
    s.focus = Pane::Tracks;
    s
}

/// Library with playlists A and B (and an album), B's tracks already loaded.
fn library_with(uris: &[&str]) -> AppState {
    let mut s = AppState::new();
    s.playlists.absorb(page(uris.iter().map(|u| playlist(u)).collect(), uris.len() as u32));
    s.focus = Pane::Library;
    s
}

#[test]
fn a_list_still_loading_isnt_asked_for_again_after_looking_elsewhere() {
    let (a, b) = ("spotify:playlist:a", "spotify:playlist:b");
    let mut s = library_with(&[a, b]);
    let open = |s: &mut AppState, row: usize| {
        s.focus = Pane::Library;
        s.playlists.selected = row;
        fetched_tracks_at(&reduce(s, Action::ActivateSelection))
    };
    assert_eq!((open(&mut s, 0), open(&mut s, 1), open(&mut s, 0)), (Some(0), Some(0), None), "a is on its way");
    reduce(&mut s, Action::LoadedTracks(a.into(), page(vec![track(1)], 1)));
    assert_eq!(s.tracks.items.len(), 1, "the one reply fills it");
    reduce(&mut s, Action::PortFailed(Effect::FetchTracks { context: b.into(), offset: 0 }, "offline".into()));
    assert_eq!(open(&mut s, 1), Some(0), "a failed one is asked again");
}

#[test]
fn opening_an_item_moves_the_keys_to_it() {
    let mut s = AppState::new();
    s.playlists.absorb(page(vec![playlist("spotify:playlist:p")], 1));
    s.focus = Pane::Library;
    reduce(&mut s, Action::ActivateSelection);
    assert_eq!(s.focus, Pane::Tracks, "a playlist");

    s.artists.absorb(page(vec![artist(ARTIST)], 1));
    s.lib_mode = LibraryMode::Artists;
    s.focus = Pane::Library;
    reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(s.view, View::Artist(_)));
    assert_eq!(s.focus, Pane::Tracks, "an artist page");
}

#[test]
fn tracks_page_in_near_end() {
    let mut s = state_with(50, 120, 0);
    s.focus = Pane::Tracks;
    s.tracks.selected = 39;
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(fetched_tracks_at(&settle(&mut s)), Some(50));
    assert!(s.tracks.loading);
}

#[test]
fn paging_waits_for_the_cursor_to_rest() {
    let mut s = state_with(50, 120, 0);
    s.focus = Pane::Tracks;
    s.tracks.selected = 30;
    for _ in 0..19 {
        assert!(reduce(&mut s, Action::MoveSelection(1)).is_empty(), "no call while moving");
    }
    assert_eq!(s.tracks.selected, 49, "at the end of what's loaded");
    assert_eq!(fetched_tracks_at(&reduce(&mut s, Action::Tick)), None, "not rested yet");
    // Held at the hard stop the cursor doesn't move, so the rest isn't pushed out.
    let due = s.page_due;
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.page_due, due);
    assert_eq!(fetched_tracks_at(&settle(&mut s)), Some(50), "one call once it rests");
    assert_eq!(fetched_tracks_at(&settle(&mut s)), None, "and only one");
}

#[test]
fn top_is_a_hard_stop_while_more_can_load() {
    let mut s = paged_tracks(50, 120);
    reduce(&mut s, Action::MoveSelection(-1));
    assert_eq!(s.tracks.selected, 0);
}

#[test]
fn bottom_is_a_hard_stop_while_more_can_load() {
    let mut s = paged_tracks(50, 120);
    s.tracks.selected = 49;
    s.tracks.loading = true;
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.tracks.selected, 49);
}

#[test]
fn wraps_both_ways_once_fully_loaded() {
    let mut s = paged_tracks(5, 5);
    reduce(&mut s, Action::MoveSelection(-1));
    assert_eq!(s.tracks.selected, 4);
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.tracks.selected, 0);
}

#[test]
fn artists_page_in_by_cursor() {
    let mut s = AppState::new();
    let items = (0..50).map(|i| artist(&format!("spotify:artist:a{i}"))).collect();
    s.artists.absorb(page(items, 80));
    s.focus = Pane::Library;
    s.lib_mode = LibraryMode::Artists;
    s.artists.selected = 39;
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(matches!(fx.as_slice(), [Effect::FetchArtists { after: Some(a) }] if a == "spotify:artist:a49"));
}

#[test]
fn repeat_opens_while_loading_cost_one_call() {
    let mut s = library_with(&["spotify:playlist:a"]);
    assert_eq!(open(&mut s, 0).len(), 1);
    assert!(open(&mut s, 0).is_empty(), "list already loading");

    assert_eq!(reduce(&mut s, Action::SetLibraryMode(LibraryMode::Artists)).len(), 1);
    reduce(&mut s, Action::SetLibraryMode(LibraryMode::Albums));
    assert!(reduce(&mut s, Action::SetLibraryMode(LibraryMode::Artists)).is_empty(), "artists already loading");
    assert!(reduce(&mut s, Action::SetLibraryMode(LibraryMode::Albums)).is_empty(), "albums already loading");
}

#[test]
fn reopening_a_list_is_instant_and_keeps_the_cursor() {
    let (a, b) = ("spotify:playlist:a", "spotify:playlist:b");
    let mut s = library_with(&[a, b]);
    assert_eq!(fetched_tracks_at(&open(&mut s, 0)), Some(0));
    load(&mut s, a, 5);
    s.tracks.selected = 3;

    assert_eq!(fetched_tracks_at(&open(&mut s, 1)), Some(0));
    load(&mut s, b, 2);

    // Back to A: no request, same tracks, cursor where it was.
    assert!(open(&mut s, 0).is_empty());
    assert_eq!(s.tracks.items.len(), 5);
    assert_eq!(s.tracks.selected, 3);
    assert_eq!(s.active_context.as_deref(), Some(a));
}

#[test]
fn playlists_go_stale_but_albums_dont() {
    let (pl, al) = ("spotify:playlist:a", "spotify:album:x");
    let mut s = library_with(&[pl, al]);
    open(&mut s, 0);
    load(&mut s, pl, 3);
    open(&mut s, 1);
    load(&mut s, al, 3);
    open(&mut s, 0); // leave the album so it's saved

    let hour = Duration::from_secs(3600);
    s.track_cache.age(pl, hour);
    s.track_cache.age(al, hour);
    assert!(open(&mut s, 1).is_empty(), "album served from cache");
    assert_eq!(fetched_tracks_at(&open(&mut s, 0)), Some(0), "stale playlist refetched");
}

#[test]
fn opening_a_playlist_fills_its_stats() {
    let mut s = AppState::new();
    s.playlists.absorb(page(vec![playlist(CTX)], 1));
    s.active_context = Some(CTX.into());
    reduce(&mut s, Action::LoadedTracks(CTX.into(), page((0..3).map(track).collect(), 3)));
    assert_eq!(s.playlists.items[0].track_count, 3);
    assert_eq!(s.playlist_lengths.get(CTX), Some(&Some(Duration::from_secs(540))));
}

#[test]
fn playlists_page_in_near_end() {
    let mut s = AppState::new();
    let items = (0..50).map(|i| playlist(&format!("p{i}"))).collect();
    s.playlists.absorb(page(items, 120));
    s.focus = Pane::Library;
    s.lib_mode = LibraryMode::Playlists;
    s.playlists.selected = 39;
    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(fx.iter().any(|e| matches!(e, Effect::FetchPlaylists { offset: 50 })));
}

#[test]
fn an_opened_album_is_known_from_the_cache() {
    let mut s = AppState::new();
    let uri = "spotify:album:a";
    s.active_context = Some(uri.into());
    s.tracks.absorb(Page { items: vec![track(1), track(2)], offset: 0, total: 2, skipped: 0 });
    s.tracks_duration = Duration::from_secs(600);
    assert_eq!(s.opened_list_info(uri), Some((2, Some(Duration::from_secs(600)))), "on screen");
    s.track_cache.put(uri, &s.tracks, s.tracks_duration, true);
    s.active_context = Some("spotify:playlist:p".into());
    assert_eq!(s.opened_list_info(uri), Some((2, Some(Duration::from_secs(600)))), "after leaving it");
    assert_eq!(s.opened_list_info("spotify:album:never"), None);
}

fn named_artist(id: &str, name: &str) -> model::Artist {
    model::Artist { uri: format!("spotify:artist:{id}"), name: name.into() }
}

fn list_calls(fx: &[Effect]) -> Vec<&Effect> {
    fx.iter()
        .filter(|e| {
            matches!(e, Effect::FetchPlaylists { .. } | Effect::FetchArtists { .. } | Effect::FetchAlbums { .. })
        })
        .collect()
}

/// The Artists list with `names` loaded of `total`, focused.
fn artists_named(names: &[&str], total: u32) -> AppState {
    let mut s = AppState::new();
    let items = names.iter().enumerate().map(|(i, n)| named_artist(&format!("a{i}"), n)).collect();
    s.artists.absorb(page(items, total));
    s.lib_mode = LibraryMode::Artists;
    s.focus = Pane::Library;
    s
}

#[test]
fn a_name_filter_shows_what_is_loaded_at_no_cost() {
    let mut s = artists_named(&["Nas", "The Beatles", "Björk", "Beat Happening"], 4);
    assert!(command(&mut s, "/beat").is_empty());
    assert_eq!(s.artists.selected, 1, "on the first match");
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.artists.selected, 3, "skips what the filter hides");
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.artists.selected, 1, "all loaded: wraps over the matches");
    assert!(list_calls(&settle(&mut s)).is_empty());
    assert!(matches!(s.artists.picked(s.lib_filter()), Some(a) if a.name == "The Beatles"));
}

#[test]
fn a_filtered_list_reads_more_only_from_its_last_match() {
    let mut names = vec!["x"; 50];
    names[3] = "Beat A";
    names[10] = "Beat B";
    let mut s = artists_named(&names, 80);
    assert!(command(&mut s, "/beat").is_empty());
    assert!(list_calls(&settle(&mut s)).is_empty(), "nothing without a key");

    reduce(&mut s, Action::MoveSelection(1));
    let fx = settle(&mut s);
    assert!(
        matches!(list_calls(&fx)[..], [Effect::FetchArtists { after: Some(a) }] if a == "spotify:artist:a49"),
        "{fx:?}"
    );
    reduce(&mut s, Action::MoveSelection(1));
    assert!(list_calls(&settle(&mut s)).is_empty(), "one page at a time");

    reduce(&mut s, Action::LoadedArtists(page(vec![named_artist("n", "Beat C")], 80)));
    assert!(list_calls(&settle(&mut s)).is_empty(), "never on its own");
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.artists.items[s.artists.selected].name, "Beat C");
}

#[test]
fn a_filter_with_no_match_loaded_reads_on_only_when_asked() {
    let mut s = artists_named(&["Nas"; 50], 80);
    assert!(command(&mut s, "/beat").is_empty());
    assert!(list_calls(&settle(&mut s)).is_empty());
    assert!(s.artists.picked(s.lib_filter()).is_none(), "Enter opens nothing");
    reduce(&mut s, Action::MoveSelection(1));
    assert!(matches!(list_calls(&settle(&mut s))[..], [Effect::FetchArtists { .. }]));
}

#[test]
fn a_fully_loaded_list_never_reads_for_a_filter() {
    let mut s = artists_named(&["Nas"], 1);
    command(&mut s, "/beat");
    reduce(&mut s, Action::MoveSelection(1));
    assert!(list_calls(&settle(&mut s)).is_empty());
}

#[test]
fn each_list_keeps_its_filter_and_slash_alone_clears_it() {
    let mut s = artists_named(&["Nas", "The Beatles"], 2);
    command(&mut s, "/beat");
    reduce(&mut s, Action::SetLibraryMode(LibraryMode::Playlists));
    assert_eq!(s.lib_filter(), "", "playlists: unfiltered");
    reduce(&mut s, Action::SetLibraryMode(LibraryMode::Artists));
    assert_eq!(s.lib_filter(), "beat");
    reduce(&mut s, Action::Back);
    assert_eq!(s.lib_filter(), "beat", "Esc only goes back");
    command(&mut s, "/");
    assert_eq!(s.lib_filter(), "");
}

#[test]
fn playlist_lengths_skip_what_the_filter_hides() {
    let mut s = AppState::new();
    let named = |u: &str, n: &str| Playlist { name: n.into(), ..playlist(u) };
    reduce(&mut s, Action::LoadedPlaylists(page(vec![named("a", "Rock"), named("b", "Chill")], 2)));
    s.focus = Pane::Library;
    command(&mut s, "/chill");
    let fx = reduce(&mut s, Action::Tick);
    assert!(matches!(fx.as_slice(), [Effect::FetchPlaylistLengths { uri, .. }] if uri == "b"), "{fx:?}");
}

/// A track list with `titles` loaded of `total`, focused.
fn tracks_titled(titles: &[&str], total: u32) -> AppState {
    let mut s = paged_tracks(titles.len(), total);
    for (t, title) in s.tracks.items.iter_mut().zip(titles) {
        t.title = title.to_string();
    }
    s
}

#[test]
fn a_track_filter_shows_matches_and_plays_the_whole_list() {
    let mut s = tracks_titled(&["Intro", "Love Song", "Outro", "Lovely"], 4);
    assert!(command(&mut s, "/love").is_empty());
    assert_eq!(s.tracks.selected, 1);
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.tracks.selected, 3, "skips what the filter hides");
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert_eq!(played(&fx), Some("spotify:track:3"));
    assert_eq!(s.play_queue.items.len(), 4, "the queue is the whole list");
}

#[test]
fn a_filtered_track_list_reads_more_only_from_its_last_match() {
    let mut titles = vec!["x"; 50];
    titles[2] = "Love A";
    titles[9] = "Love B";
    let mut s = tracks_titled(&titles, 80);
    command(&mut s, "/love");
    assert!(fetched_tracks_at(&settle(&mut s)).is_none(), "nothing without a key");
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(fetched_tracks_at(&settle(&mut s)), Some(50));
    reduce(&mut s, Action::MoveSelection(1));
    assert!(fetched_tracks_at(&settle(&mut s)).is_none(), "one page at a time");
}

#[test]
fn a_track_filter_clears_when_another_list_opens_or_on_g() {
    let mut s = tracks_titled(&["Intro", "Love Song"], 2);
    command(&mut s, "/love");
    s.playlists.absorb(page(vec![playlist("spotify:playlist:p")], 1));
    s.focus = Pane::Library;
    reduce(&mut s, Action::ActivateSelection);
    assert_eq!(s.tracks_filter, "");

    let mut s = tracks_titled(&["Intro", "Love Song"], 2);
    command(&mut s, "/love");
    reduce(&mut s, Action::GoToPlaying);
    assert_eq!(s.tracks_filter, "", "the playing song must show");
    assert_eq!(s.tracks.selected, 0);
}

#[test]
fn a_song_left_out_still_counts_where_the_next_page_starts() {
    let mut s = AppState::new();
    s.active_context = Some(CTX.into());
    let first = Page { skipped: 1, ..page((0..49).map(track).collect(), 60) };
    reduce(&mut s, Action::LoadedTracks(CTX.into(), first));
    s.tracks.selected = 48;
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(fetched_tracks_at(&settle(&mut s)), Some(50));

    reduce(&mut s, Action::LoadedTracks(CTX.into(), page_at((50..60).map(track).collect(), 60, 50)));
    for list in [&s.tracks, &s.play_queue] {
        assert_eq!((list.items.len(), list.total), (59, 59), "no song twice, on screen or in the queue");
        assert!(!list.has_more(), "and nothing more to ask for");
    }
}

#[test]
fn a_page_waiting_for_the_cursor_to_rest_never_loads_the_other_panel() {
    let mut s = state_with(50, 100, 0);
    s.tracks.selected = 49;
    s.playlists.absorb(page((0..3).map(|i| playlist(&format!("spotify:playlist:{i}"))).collect(), 3));
    s.focus = Pane::Library;
    reduce(&mut s, Action::MoveSelection(1));
    reduce(&mut s, Action::CyclePane);
    assert_eq!(fetched_tracks_at(&settle(&mut s)), None);
}

const GYM: &str = "spotify:playlist:gym";
const LIKED: &str = model::LIKED_URI;

fn lists(gym: &str, songs: u32) -> Vec<Playlist> {
    let row = |uri: &str, version: &str| Playlist { version: Some(version.into()), ..playlist(uri) };
    vec![row(model::LIKED_URI, "l"), Playlist { track_count: songs, ..row(GYM, gym) }, row("spotify:playlist:b", "b")]
}

/// Playlist b, then Gym (3 songs) opened, Gym on screen.
fn on_gym() -> AppState {
    let mut s = AppState::new();
    reduce(&mut s, Action::LoadedPlaylists(page(lists("v1", 3), 3)));
    for (row, uri) in [(2, "spotify:playlist:b"), (1, GYM)] {
        open(&mut s, row);
        load(&mut s, uri, 3);
    }
    s.focus = Pane::Tracks;
    s
}

/// Which list `:refresh` asks about; "" for the library's rows.
fn refreshes(s: &mut AppState) -> Option<String> {
    match command(s, "refresh").pop() {
        Some(Effect::RecheckList { uri }) => Some(uri),
        Some(Effect::RecheckPlaylists) => Some(String::new()),
        _ => None,
    }
}

fn gym_now(s: &mut AppState, version: &str, songs: u32) -> Vec<Effect> {
    let row = lists(version, songs).remove(1);
    reduce(s, Action::RecheckedList(GYM.into(), Some(row)))
}

fn in_30_s(s: &mut AppState) {
    s.refreshed_at = s.refreshed_at.map(|t| t - Duration::from_secs(30));
}

/// The page asked for in the background: which list, from where.
fn updates(fx: &[Effect]) -> Option<(&str, u32)> {
    match fx {
        [] => None,
        [e @ Effect::UpdateTracks { context, offset }] if e.is_background() => Some((context, *offset)),
        _ => panic!("one background call at a time: {fx:?}"),
    }
}

/// `n` of `now`'s songs from `at`, as Spotify sends them.
fn songs_from(now: &[usize], at: u32, n: usize) -> Page<Track> {
    let songs = now.iter().skip(at as usize).take(n).copied().map(track).collect();
    page_at(songs, now.len() as u32, at)
}

/// An update reads as many as one call can bring.
fn arrives(s: &mut AppState, uri: &str, now: &[usize], at: u32) -> Vec<Effect> {
    let n = if uri == LIKED { 50 } else { 100 };
    reduce(s, Action::UpdatedTracks(uri.into(), songs_from(now, at, n)))
}

/// `uri` opened with the first `loaded` songs of `was`, the cursor on `row`, then
/// refreshed: elsewhere it became `now`. Answers for as long as it asks, and
/// counts the calls.
fn refreshed(uri: &str, was: &[usize], loaded: usize, row: usize, now: &[usize]) -> (AppState, usize) {
    let mut s = AppState::new();
    reduce(&mut s, Action::LoadedPlaylists(page(lists("v1", was.len() as u32), 3)));
    open(&mut s, if uri == GYM { 1 } else { 0 });
    let songs = was[..loaded].iter().copied().map(track).collect();
    reduce(&mut s, Action::LoadedTracks(uri.into(), page(songs, was.len() as u32)));
    s.focus = Pane::Tracks;
    s.tracks.selected = row;
    refreshes(&mut s);
    let changed = Playlist { track_count: now.len() as u32, version: Some("v2".into()), ..playlist(uri) };
    let mut fx = reduce(&mut s, Action::RecheckedList(uri.into(), Some(changed)));
    let mut calls = 0;
    while let Some((_, at)) = updates(&fx) {
        assert_eq!((s.tracks.items.len(), s.tracks.selected, s.tracks.loading), (loaded, row, false), "untouched");
        calls += 1;
        fx = arrives(&mut s, uri, now, at);
    }
    assert!(s.updates.is_empty());
    (s, calls)
}

fn ids(s: &AppState) -> Vec<usize> {
    s.tracks.items.iter().map(|t| t.uri.rsplit(':').next().unwrap().parse().unwrap()).collect()
}

#[test]
fn refresh_reads_the_songs_again_only_if_they_changed() {
    let mut s = on_gym();
    assert_eq!(refreshes(&mut s).as_deref(), Some(GYM), "only about this one");
    assert_eq!(refreshes(&mut s), None, "one at a time");
    assert!(gym_now(&mut s, "v1", 3).is_empty(), "unchanged");
    assert_eq!(refreshes(&mut s), None, "every 30 seconds");

    in_30_s(&mut s);
    refreshes(&mut s);
    assert_eq!(updates(&gym_now(&mut s, "v2", 4)), Some((GYM, 0)));
    in_30_s(&mut s);
    assert_eq!(refreshes(&mut s), None, "already being updated");
    assert!(arrives(&mut s, GYM, &[9, 0, 1, 2], 0).is_empty());
    assert_eq!(ids(&s), [9, 0, 1, 2]);
    assert!(open(&mut s, 2).is_empty(), "b didn't change: from memory");
    assert!(open(&mut s, 1).is_empty(), "and Gym is up to date");
}

#[test]
fn an_update_reads_as_many_songs_as_were_loaded_and_keeps_the_cursor_on_its_song() {
    let was: Vec<usize> = (0..200).collect();
    let on_top: Vec<usize> = [900, 901].into_iter().chain(0..200).collect();
    // All of it was loaded, so all of it is read: shuffle covers the whole list.
    let (s, calls) = refreshed(GYM, &was, 200, 10, &on_top);
    assert_eq!((s.tracks.selected, calls), (12, 3));
    assert_eq!(ids(&s), on_top);
    // Half of it was; row 99 moved to the next page.
    for (row, calls) in [(10, 1), (99, 2)] {
        let (s, sent) = refreshed(GYM, &was, 100, row, &on_top);
        assert_eq!((s.tracks.selected, sent), (row + 2, calls), "from row {row}");
    }
    let gone: Vec<usize> = (0..200).filter(|i| *i != 99).collect();
    let (s, calls) = refreshed(GYM, &was, 100, 99, &gone);
    assert_eq!((s.tracks.selected, calls), (99, 1), "its song is gone: the same row, no search for it");
}

#[test]
fn liked_songs_are_read_only_as_far_as_they_changed() {
    let was: Vec<usize> = (0..788).collect();
    let liked: Vec<usize> = [900].into_iter().chain(0..788).collect();
    let unliked: Vec<usize> = (0..788).filter(|i| *i != 60).collect();
    let both: Vec<usize> = [900].into_iter().chain((0..788).filter(|i| *i != 60)).collect();
    for (now, most) in [(&liked, 1), (&unliked, 2), (&both, 2), (&was, 1)] {
        let (s, calls) = refreshed(LIKED, &was, 788, 300, now);
        assert_eq!((&ids(&s), s.tracks.total), (now, now.len() as u32));
        assert_eq!(s.tracks.items[s.tracks.selected].uri, track(300).uri);
        assert_eq!(calls, most);
        // Partly loaded, the next page starts where the songs here end.
        let (s, _) = refreshed(LIKED, &was, 150, 20, now);
        assert_eq!(ids(&s), now[..s.tracks.items.len()]);
        assert!(s.tracks.items.len() >= 149 && s.tracks.has_more());
    }
}

#[test]
fn an_update_keeps_the_cursor_on_the_same_copy_of_a_song() {
    let was: Vec<usize> = (0..60).chain([3]).collect();
    let now: Vec<usize> = [900].into_iter().chain(0..60).chain([3]).collect();
    let (s, _) = refreshed(GYM, &was, 61, 60, &now);
    assert_eq!(s.tracks.selected, 61, "the second copy, not the first");
}

#[test]
fn an_update_goes_on_while_the_user_is_elsewhere() {
    let mut s = on_gym();
    s.tracks.selected = 1;
    refreshes(&mut s);
    gym_now(&mut s, "v2", 120);
    assert!(open(&mut s, 2).is_empty());
    assert!(open(&mut s, 1).is_empty(), "the songs here will do meanwhile");
    assert_eq!(ids(&s), [0, 1, 2]);
    open(&mut s, 2);
    let now: Vec<usize> = (900..903).chain(0..117).collect();
    assert_eq!(updates(&arrives(&mut s, GYM, &now, 0)), Some((GYM, 100)));
    assert!(arrives(&mut s, GYM, &now, 100).is_empty());
    assert_eq!(s.active_context.as_deref(), Some("spotify:playlist:b"), "nothing moves on screen");
    assert!(open(&mut s, 1).is_empty(), "it's here already");
    assert_eq!((ids(&s), s.tracks.selected), (now, 4));
}

#[test]
fn updates_go_one_after_the_other_and_before_the_lengths() {
    let mut s = on_gym();
    refreshes(&mut s);
    gym_now(&mut s, "v2", 4);
    open(&mut s, 2);
    in_30_s(&mut s);
    s.focus = Pane::Tracks;
    assert_eq!(refreshes(&mut s).as_deref(), Some("spotify:playlist:b"));
    let b = Playlist { version: Some("b2".into()), ..playlist("spotify:playlist:b") };
    assert!(reduce(&mut s, Action::RecheckedList(b.uri.clone(), Some(b))).is_empty(), "Gym is first");
    assert!(reduce(&mut s, Action::Tick).is_empty(), "no lengths meanwhile");
    assert_eq!(updates(&arrives(&mut s, GYM, &[0, 1, 2, 3], 0)), Some(("spotify:playlist:b", 0)));
}

#[test]
fn an_update_that_fails_keeps_the_songs_and_can_be_tried_again() {
    let mut s = on_gym();
    refreshes(&mut s);
    let sent = gym_now(&mut s, "v2", 4).remove(0);
    reduce(&mut s, Action::PortFailed(sent, "offline".into()));
    assert!(s.tracks.items.len() == 3 && s.updates.is_empty() && s.last_error.is_some());
    in_30_s(&mut s);
    refreshes(&mut s);
    assert_eq!(updates(&gym_now(&mut s, "v2", 4)), Some((GYM, 0)), "not taken for up to date");
}

#[test]
fn refresh_on_the_library_updates_its_rows_and_what_changed_is_read_when_opened() {
    let mut s = on_gym();
    open(&mut s, 2);
    let mut now = lists("v2", 4);
    now.insert(1, playlist("spotify:playlist:new"));
    s.focus = Pane::Library;
    assert_eq!(refreshes(&mut s).as_deref(), Some(""));
    assert!(reduce(&mut s, Action::Rechecked(page(now.clone(), 4))).is_empty(), "b is on screen, unchanged");
    assert_eq!((s.playlists.items.len(), s.playlists.selected), (4, 3), "the new one is in, the cursor on its row");
    assert_eq!(fetched_tracks_at(&open(&mut s, 2)), Some(0), "Gym changed: read when opened");
}

#[test]
fn a_list_that_changes_again_while_it_updates_is_read_from_the_start() {
    let mut s = on_gym();
    refreshes(&mut s);
    gym_now(&mut s, "v2", 1);
    in_30_s(&mut s);
    s.focus = Pane::Library;
    refreshes(&mut s);
    assert!(reduce(&mut s, Action::Rechecked(page(lists("v3", 1), 3))).is_empty(), "one is on its way");
    assert_eq!(updates(&arrives(&mut s, GYM, &[5], 0)), Some((GYM, 0)));
    arrives(&mut s, GYM, &[6], 0);
    assert_eq!(ids(&s), [6]);
}

#[test]
fn refresh_never_undoes_a_change_made_here_meanwhile() {
    let take_out = |i| Edit::TakeOut { playlist: playlist(GYM), track: track(i) };
    // While it asks: the answer is dropped.
    let mut s = on_gym();
    refreshes(&mut s);
    reduce(&mut s, Action::Edited(take_out(1)));
    assert!(gym_now(&mut s, "v1", 3).is_empty());
    assert_eq!(ids(&s), [0, 2]);
    assert!(refreshes(&mut s).is_some(), "and it can be asked again at once");

    // While its pages load: the one on its way is read again, those in follow the edit.
    let mut s = on_gym();
    refreshes(&mut s);
    let mut now: Vec<usize> = (0..120).collect();
    gym_now(&mut s, "v2", 120);
    assert_eq!(updates(&arrives(&mut s, GYM, &now, 0)), Some((GYM, 100)));
    s.changing = true;
    reduce(&mut s, Action::Edited(take_out(1)));
    let old = now.clone();
    now.remove(1);
    assert_eq!(updates(&arrives(&mut s, GYM, &old, 100)), Some((GYM, 99)));
    // A page that comes before Spotify confirms waits for that, sending nothing.
    s.changing = true;
    assert!(arrives(&mut s, GYM, &now, 99).is_empty());
    assert!(reduce(&mut s, Action::Tick).is_empty());
    reduce(&mut s, Action::Edited(take_out(2)));
    now.remove(1);
    assert_eq!(updates(&reduce(&mut s, Action::Tick)), Some((GYM, 98)));
    arrives(&mut s, GYM, &now, 98);
    assert_eq!(ids(&s), now, "every song once, neither of those two");
}

#[test]
fn scrolling_on_during_an_update_still_loads_at_once() {
    let mut s = AppState::new();
    reduce(&mut s, Action::LoadedPlaylists(page(lists("v1", 200), 3)));
    open(&mut s, 1);
    let songs: Vec<usize> = (0..200).collect();
    reduce(&mut s, Action::LoadedTracks(GYM.into(), songs_from(&songs, 0, 100)));
    refreshes(&mut s);
    gym_now(&mut s, "v2", 200);
    s.tracks.selected = 99;
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(fetched_tracks_at(&settle(&mut s)), Some(100));
    arrives(&mut s, GYM, &songs, 0);
    assert!(s.tracks.loading, "that page still counts");
    reduce(&mut s, Action::LoadedTracks(GYM.into(), songs_from(&songs, 100, 50)));
    assert_eq!(ids(&s), songs[..150]);
}

#[test]
fn a_playlist_emptied_elsewhere_is_read_again_only_once() {
    let (mut s, calls) = refreshed(GYM, &[0, 1, 2], 3, 1, &[]);
    assert_eq!((calls, s.tracks.items.len()), (1, 0));
    in_30_s(&mut s);
    refreshes(&mut s);
    assert!(gym_now(&mut s, "v2", 0).is_empty(), "it's still empty");
}

#[test]
fn refresh_says_so_when_nothing_changed_after_all() {
    let said = |s: &AppState| s.notice.as_ref().map(|(_, msg)| msg.clone());
    // An edit made here gives the playlist a new version, with the songs already here.
    let (s, _) = refreshed(GYM, &[0, 1, 2], 3, 0, &[0, 1, 2]);
    assert_eq!(said(&s).as_deref(), Some("Nothing changed"));
    // Two of its five songs aren't available: the row counts the three that are.
    let mut s = on_gym();
    s.focus = Pane::Library;
    refreshes(&mut s);
    reduce(&mut s, Action::Rechecked(page(lists("v1", 5), 3)));
    assert_eq!(said(&s).as_deref(), Some("Nothing changed"));
    assert_eq!(s.playlists.items[1].track_count, 3);
}

#[test]
fn a_refresh_never_leaves_the_cursor_on_a_row_the_filter_hides() {
    let mut s = on_gym();
    s.tracks.items[1].title = "match".into();
    s.tracks_filter = "match".into();
    s.tracks.selected = 1;
    refreshes(&mut s);
    gym_now(&mut s, "v2", 3);
    let other = Track { title: "match too".into(), ..track(7) };
    reduce(&mut s, Action::UpdatedTracks(GYM.into(), page(vec![track(0), track(5), other], 3)));
    assert_eq!(s.tracks.selected, 2);

    let mut s = on_gym();
    s.focus = Pane::Library;
    s.playlists.items.iter_mut().for_each(|p| p.name = p.uri.clone());
    s.lib_filters[LibraryMode::Playlists.index()] = "playlist".into();
    refreshes(&mut s);
    // Gym is gone, and Liked Songs, which the filter hides, is on its row.
    let now = [2, 0].map(|i| s.playlists.items[i].clone()).to_vec();
    reduce(&mut s, Action::Rechecked(page(now, 2)));
    assert_eq!(s.playlists.selected, 0);
}
