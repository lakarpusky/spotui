//! Search: debounce, spacing, paging, stale replies.

use super::*;

fn loaded_search(
    q: &str,
    cat: model::SearchCategory,
    offset: u32,
    results: model::SearchResults,
    total: u32,
) -> Action {
    Action::LoadedSearch { query: q.into(), cat, offset, page: crate::app::ports::SearchPage { results, total } }
}

fn search_for(s: &mut AppState, q: &str) {
    reduce(s, Action::OpenSearch);
    for c in q.chars() {
        reduce(s, Action::SearchInput(c));
    }
    reduce(s, Action::ActivateSelection);
}

fn songs(range: std::ops::Range<usize>) -> model::SearchResults {
    model::SearchResults::Tracks(range.map(track).collect())
}

fn search_len(s: &AppState) -> usize {
    match &s.overlay {
        Overlay::Search { results: Loadable::Loaded(r), .. } => r.len(),
        _ => 0,
    }
}

fn named_songs(names: &[&str]) -> model::SearchResults {
    model::SearchResults::Tracks(
        names.iter().enumerate().map(|(i, n)| Track { title: (*n).into(), ..track(i + 100) }).collect(),
    )
}

#[test]
fn a_song_played_from_search_keeps_no_loading_state_of_the_last_list() {
    let mut s = state_with(3, 10, 0);
    s.tracks.loading = true;
    search_for(&mut s, "ab");
    reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(50..51), 1));
    reduce(&mut s, Action::ActivateSelection);
    assert_eq!(s.active_context.as_deref(), Some("spotui:search"));
    assert!(!s.tracks.loading && !s.tracks.failed, "it would never clear");
}

#[test]
fn closing_a_failed_search_clears_its_error() {
    let mut s = AppState::new();
    search_for(&mut s, "ab");
    let sent = Effect::Search { query: "ab".into(), cat: model::SearchCategory::Songs, offset: 0 };
    reduce(&mut s, Action::PortFailed(sent, "Invalid limit".into()));
    assert!(matches!(&s.overlay, Overlay::Search { results: Loadable::Failed, .. }));
    assert!(s.last_error.is_some());
    reduce(&mut s, Action::CloseSearch);
    assert!(s.last_error.is_none());
}

#[test]
fn search_result_for_other_category_is_ignored() {
    let mut s = AppState::new();
    search_for(&mut s, "ab");
    reduce(&mut s, loaded_search("ab", model::SearchCategory::Artists, 0, model::SearchResults::Artists(vec![]), 0));
    let Overlay::Search { results, .. } = &s.overlay else { panic!("search closed") };
    assert!(matches!(results, Loadable::Loading));
}

#[test]
fn a_typed_query_costs_one_search_once_typing_pauses() {
    let mut s = AppState::new();
    reduce(&mut s, Action::OpenSearch);
    let typed: Vec<Effect> = "bohemian".chars().flat_map(|c| reduce(&mut s, Action::SearchInput(c))).collect();
    assert!(typed.is_empty(), "no call per key");
    let Overlay::Search { results, .. } = &s.overlay else { panic!("search closed") };
    assert!(matches!(results, Loadable::NotLoaded), "not 'searching…' before anything is sent");
    assert!(reduce(&mut s, Action::Tick).is_empty(), "still typing");

    s.search_due = Some(Instant::now() - Duration::from_millis(1));
    let searches = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Search { .. })).count();
    let fx = reduce(&mut s, Action::Tick);
    assert_eq!(searches(&fx), 1);
    assert!(matches!(fx.as_slice(), [Effect::Search { query, offset: 0, .. }] if query == "bohemian"));
    assert_eq!(searches(&reduce(&mut s, Action::Tick)), 0, "sent once");
}

#[test]
fn a_new_query_starts_from_no_results() {
    let mut s = AppState::new();
    search_for(&mut s, "ab");
    reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 25));
    reduce(&mut s, Action::SearchInput('c'));
    assert_eq!(search_len(&s), 0, "typed: old results gone");

    search_for(&mut s, "ab");
    reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 25));
    reduce(&mut s, Action::SearchCategory(model::SearchCategory::Artists));
    assert_eq!(search_len(&s), 0, "other category: old results gone");
}

#[test]
fn spacing_alone_is_not_a_new_query() {
    let mut s = AppState::new();
    search_for(&mut s, "bohemian");
    reduce(&mut s, loaded_search("bohemian", model::SearchCategory::Songs, 0, songs(0..10), 25));
    for a in [Action::SearchInput(' '), Action::SearchInput(' '), Action::SearchBackspace] {
        assert!(reduce(&mut s, a).is_empty());
        assert_eq!(search_len(&s), 10, "results kept");
        assert!(s.search_due.is_none(), "nothing queued");
    }

    // Extra spaces between words: sent (and matched) as single ones.
    search_for(&mut s, "bohemian  rhapsody ");
    s.search_due = Some(Instant::now() - Duration::from_millis(1));
    let fx = reduce(&mut s, Action::Tick);
    assert!(matches!(fx.as_slice(), [Effect::Search { query, .. }] if query == "bohemian rhapsody"));
    reduce(&mut s, loaded_search("bohemian rhapsody", model::SearchCategory::Songs, 0, songs(0..10), 25));
    assert_eq!(search_len(&s), 10, "reply matches the spaced query");
}

#[test]
fn erasing_searches_what_is_left_once_it_pauses() {
    let mut s = AppState::new();
    search_for(&mut s, "bohemian");
    let erased: Vec<Effect> = (0..3).flat_map(|_| reduce(&mut s, Action::SearchBackspace)).collect();
    assert!(erased.is_empty(), "no call per key");
    s.search_due = Some(Instant::now() - Duration::from_millis(1));
    let fx = reduce(&mut s, Action::Tick);
    assert!(matches!(fx.as_slice(), [Effect::Search { query, .. }] if query == "bohem"));

    (0..4).for_each(|_| {
        reduce(&mut s, Action::SearchBackspace);
    });
    assert!(s.search_due.is_none(), "under 2 chars: nothing queued");
}

#[test]
fn search_result_for_an_older_query_is_ignored() {
    let mut s = AppState::new();
    search_for(&mut s, "radio");
    reduce(&mut s, loaded_search("ra", model::SearchCategory::Songs, 0, songs(0..10), 40));
    assert_eq!(search_len(&s), 0);
}

#[test]
fn search_pages_in_near_the_end_and_appends() {
    let mut s = AppState::new();
    search_for(&mut s, "ab");
    reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 25));

    reduce(&mut s, Action::MoveSelection(7));
    let fx = settle(&mut s);
    assert!(matches!(fx.as_slice(), [Effect::Search { offset: 10, .. }]));
    // Already loading: no duplicate request.
    reduce(&mut s, Action::MoveSelection(1));
    assert!(settle(&mut s).is_empty());

    reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 10, songs(10..20), 25));
    assert_eq!(search_len(&s), 20);
    let Overlay::Search { selected, .. } = &s.overlay else { panic!("search closed") };
    assert_eq!(*selected, 8);
}

#[test]
fn search_drops_repeats_but_pages_by_raw_count() {
    let mut s = AppState::new();
    search_for(&mut s, "ab");
    // "One" twice in the first page (two releases of the same song).
    let fx = reduce(
        &mut s,
        loaded_search(
            "ab",
            model::SearchCategory::Songs,
            0,
            named_songs(&["One", "Two", "one", "Three", "Four", "5", "6", "7"]),
            20,
        ),
    );
    assert!(fx.is_empty());
    assert_eq!(search_len(&s), 7);

    // The next page's offset is the raw count (8), not the 7 listed.
    reduce(&mut s, Action::MoveSelection(4));
    let fx = settle(&mut s);
    assert!(matches!(fx.as_slice(), [Effect::Search { offset: 8, .. }]));
    reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 8, named_songs(&["Four", "Five", "Six"]), 20));
    assert_eq!(search_len(&s), 9);
}

#[test]
fn search_page_of_only_repeats_fetches_the_next() {
    let mut s = AppState::new();
    search_for(&mut s, "ab");
    // Only 2 results listed: already near the end, so the next page loads at once.
    let fx = reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, named_songs(&["One", "Two"]), 20));
    assert!(matches!(fx.as_slice(), [Effect::Search { offset: 2, .. }]));
    // That page is all repeats: nothing new to show, so keep going.
    let fx = reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 2, named_songs(&["One", "Two"]), 20));
    assert_eq!(search_len(&s), 2);
    assert!(matches!(fx.as_slice(), [Effect::Search { offset: 4, .. }]));
}

#[test]
fn search_stops_paging_at_total() {
    let mut s = AppState::new();
    search_for(&mut s, "ab");
    reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..10), 10));
    assert!(reduce(&mut s, Action::MoveSelection(9)).is_empty());
}

#[test]
fn search_results_are_not_cached() {
    let mut s = AppState::new();
    s.active_context = Some("spotui:search".into());
    load(&mut s, "spotui:search", 3);
    assert!(!s.track_cache.contains("spotui:search"));
}

#[test]
fn a_query_never_outgrows_what_spotify_accepts() {
    let mut s = AppState::new();
    reduce(&mut s, Action::OpenSearch);
    for _ in 0..300 {
        reduce(&mut s, Action::SearchInput('é'));
    }
    assert!(s.last_error.is_some(), "says why the letters stop");
    let fx = reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(&fx[..], [Effect::Search { query, .. }] if query.chars().count() == 250), "{fx:?}");
}

#[test]
fn keys_without_results_never_reach_the_list_behind() {
    let mut s = state_with(45, 100, 0);
    s.focus = Pane::Tracks;
    s.tracks.selected = 40;
    let untouched = |s: &mut AppState, when: &str| {
        for key in [Action::MoveSelection(1), Action::ActivateSelection, Action::PlaySelection] {
            assert!(reduce(s, key).is_empty(), "{when}");
        }
        let list = s.page_due.map_or(5, |(_, list)| list);
        s.page_due = Some((Instant::now(), list));
        assert_eq!(fetched_tracks_at(&reduce(s, Action::Tick)), None, "{when}");
        assert_eq!(s.tracks.selected, 40, "{when}");
    };

    search_for(&mut s, "ab");
    untouched(&mut s, "loading");
    reduce(&mut s, loaded_search("ab", model::SearchCategory::Songs, 0, songs(0..0), 0));
    untouched(&mut s, "no results");

    reduce(&mut s, Action::CloseSearch);
    search_for(&mut s, "ab");
    let sent = Effect::Search { query: "ab".into(), cat: model::SearchCategory::Songs, offset: 0 };
    reduce(&mut s, Action::PortFailed(sent, "no".into()));
    reduce(&mut s, Action::MoveSelection(1));
    assert_eq!(s.tracks.selected, 40, "failed");
    assert!(matches!(reduce(&mut s, Action::ActivateSelection)[..], [Effect::Search { .. }]), "only searches again");
}

#[test]
fn enter_sends_a_failed_search_again() {
    let mut s = AppState::new();
    reduce(&mut s, Action::OpenSearch);
    "nas".chars().for_each(|c| drop(reduce(&mut s, Action::SearchInput(c))));
    let sent = reduce(&mut s, Action::ActivateSelection).remove(0);
    reduce(&mut s, Action::PortFailed(sent, "offline".into()));
    let again = reduce(&mut s, Action::ActivateSelection);
    assert!(matches!(&again[..], [Effect::Search { query, offset: 0, .. }] if query == "nas"));
    assert!(reduce(&mut s, Action::ActivateSelection).is_empty(), "one at a time");
}
