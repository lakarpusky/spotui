//! `:sort`: the order shown and played; Spotify's order stays underneath.

use super::artist_page::{on_artist_page, release};
use super::*;
use crate::app::model::{Release, ReleaseKind};

fn titled(i: usize, title: &str) -> Track {
    Track { title: title.into(), ..track(i) }
}

/// Two songs of three loaded, nothing playing yet.
fn on_a_partial_list() -> AppState {
    let mut s = AppState::new();
    s.active_context = Some(CTX.into());
    s.focus = Pane::Tracks;
    s.tracks.absorb(page(vec![titled(0, "b"), titled(1, "c")], 3));
    s
}

fn shown(s: &AppState) -> Vec<&str> {
    s.tracks.matching("").iter().map(|&i| s.tracks.items[i].title.as_str()).collect()
}

#[test]
fn a_sort_reads_the_rest_once_then_shows_and_plays_in_that_order() {
    let mut s = on_a_partial_list();
    assert_eq!(fetched_tracks_at(&command(&mut s, "sort:title")), Some(2));
    assert_eq!(shown(&s), ["b", "c"], "nothing moves until all of it is here");

    let rest = page_at(vec![titled(2, "a")], 3, 2);
    assert_eq!(fetched_tracks_at(&reduce(&mut s, Action::LoadedTracks(CTX.into(), rest))), None);
    assert_eq!(shown(&s), ["a", "b", "c"]);
    assert_eq!(s.tracks.items[0].title, "b", "Spotify's order underneath");

    // The cursor is on the top row, "a"; it plays on to "b", then "c".
    assert_eq!(played(&reduce(&mut s, Action::ActivateSelection)), Some("spotify:track:2"));
    // Changing the view's order leaves what's playing alone.
    assert!(command(&mut s, "sort:title:desc").is_empty());
    assert_eq!(shown(&s), ["c", "b", "a"]);
    assert_eq!(played(&song_ends(&mut s)), Some("spotify:track:0"));
    assert_eq!(played(&song_ends(&mut s)), Some("spotify:track:1"));
}

#[test]
fn a_sort_that_cant_read_the_list_is_dropped_not_retried() {
    let mut s = on_a_partial_list();
    let asked = command(&mut s, "sort:time").remove(0);
    reduce(&mut s, Action::PortFailed(asked, "offline".into()));
    assert_eq!(s.tracks.sort, None);
    assert_eq!(fetched_tracks_at(&settle(&mut s)), None);
}

fn dated(id: &str, year: u16) -> Release {
    Release { year: Some(year), ..release(id, ReleaseKind::Album) }
}

fn cards(s: &AppState) -> Vec<&str> {
    let View::Artist(page) = &s.view else { panic!("not on an artist page") };
    let shown = page.shown().expect("read");
    page.choices().iter().map(|&i| shown.items[i].name.as_str()).collect()
}

fn releases_asked(fx: &[Effect]) -> Vec<(Option<ReleaseKind>, u32)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::FetchReleases { group, offset, .. } => Some((*group, *offset)),
            _ => None,
        })
        .collect()
}

#[test]
fn an_artist_page_sort_reads_the_releases_left_once() {
    let mut s = on_artist_page(vec![dated("b", 2001), dated("c", 2003)], 3);
    assert_eq!(releases_asked(&command(&mut s, "sort:year")), [(None, 2)]);
    assert_eq!(cards(&s), ["b", "c"], "nothing moves until all of it is here");

    let rest = page_at(vec![dated("a", 2002)], 3, 2);
    assert!(releases_asked(&reduce(&mut s, Action::LoadedReleases(ARTIST.into(), None, rest))).is_empty());
    assert_eq!(cards(&s), ["b", "a", "c"]);
    // The same column again turns it around, from the top.
    reduce(&mut s, Action::MoveSelection(1));
    command(&mut s, "sort:year");
    assert_eq!(cards(&s), ["c", "a", "b"]);
    assert!(matches!(&s.view, View::Artist(p) if p.selected == 0));
    assert!(command(&mut s, "sort").is_empty());
    assert_eq!(cards(&s), ["b", "c", "a"], "Spotify's order underneath");
}

#[test]
fn sorted_under_a_type_filter_only_that_type_is_read() {
    let mut s = on_artist_page(vec![dated("b", 2001), dated("c", 2003)], 30);
    assert!(releases_asked(&command(&mut s, "albums")).is_empty());
    let asked = command(&mut s, "sort:title");
    assert_eq!(releases_asked(&asked), [(Some(ReleaseKind::Album), 2)]);

    // A failed read drops the sort rather than asking again.
    let sent = asked.into_iter().find(|e| matches!(e, Effect::FetchReleases { .. })).unwrap();
    assert!(releases_asked(&reduce(&mut s, Action::PortFailed(sent, "offline".into()))).is_empty());
    assert!(matches!(&s.view, View::Artist(p) if p.sort.is_none()));
}
