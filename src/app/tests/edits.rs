//! Library edits from the command line: `:like` `:ulike` `:save` `:usave`
//! `:follow` `:ufollow` `:remove`. One call each, none when the lists here
//! already show it's done.

use super::*;
use crate::app::action::Edit;

const P: &str = "spotify:playlist:p";

fn edits(fx: &[Effect]) -> Vec<&Edit> {
    fx.iter().filter_map(|e| if let Effect::Edit(e) = e { Some(e) } else { None }).collect()
}

/// Playlist P open with tracks 0..3, track 1 picked; Liked Songs (`liked`) cached.
fn in_playlist(liked: &[usize]) -> AppState {
    let mut s = AppState::new();
    let liked_list = Paged { items: liked.iter().map(|&i| track(i)).collect(), total: liked.len() as u32, selected: 0, loading: false };
    s.track_cache.put(model::LIKED_URI, &liked_list, Duration::ZERO, true);
    s.playlists.absorb(page(vec![Playlist { name: "Mix".into(), track_count: 3, ..playlist(P) }], 1));
    s.playlists.items.insert(0, Playlist { uri: model::LIKED_URI.into(), name: "Liked Songs".into(), track_count: liked.len() as u32 });
    s.active_context = Some(P.into());
    s.tracks.absorb(page((0..3).map(track).collect(), 3));
    s.tracks.selected = 1;
    s.focus = Pane::Tracks;
    s
}

fn liked_count(s: &AppState) -> u32 {
    s.playlists.items.iter().find(|p| p.uri == model::LIKED_URI).map_or(0, |p| p.track_count)
}

#[test]
fn like_sends_one_call_and_liked_songs_follows() {
    let mut s = in_playlist(&[7]);
    let fx = command(&mut s, "like");
    assert!(matches!(edits(&fx)[..], [Edit::Like(t)] if t.uri == "spotify:track:1"), "{fx:?}");
    assert!(edits(&command(&mut s, "like")).is_empty(), "already on its way");

    let Some(Effect::Edit(edit)) = fx.into_iter().next() else { unreachable!() };
    reduce(&mut s, Action::Edited(edit));
    assert_eq!(liked_count(&s), 2);
    assert!(s.track_cache.peek(model::LIKED_URI).is_none(), "read again on its next open");
    assert_eq!(s.notice, Some(("♥", "Liked “t1”".into())));
}

#[test]
fn liking_a_song_already_liked_costs_nothing() {
    let mut s = in_playlist(&[1]);
    assert!(edits(&command(&mut s, "like")).is_empty());
    assert_eq!(s.notice.as_ref().map(|n| n.1.as_str()), Some("“t1” is already in Liked Songs"));
    assert!(edits(&command(&mut s, "ulike")).len() == 1, "liked: unliking goes out");
}

#[test]
fn unliking_a_song_not_in_a_fully_loaded_liked_list_costs_nothing() {
    let mut s = in_playlist(&[7]);
    assert!(edits(&command(&mut s, "ulike")).is_empty());
    assert_eq!(s.notice.as_ref().map(|n| n.1.as_str()), Some("“t1” isn't in Liked Songs"));
}

#[test]
fn like_with_no_song_picked_takes_the_one_playing() {
    let mut s = in_playlist(&[]);
    s.focus = Pane::Library;
    assert!(edits(&command(&mut s, "like")).is_empty(), "nothing picked, nothing playing");
    assert_eq!(s.last_error.as_deref(), Some("Pick a song, or play one."));
    s.playback.track = Some(track(9));
    assert!(matches!(edits(&command(&mut s, "like"))[..], [Edit::Like(t)] if t.uri == "spotify:track:9"));
}

#[test]
fn remove_takes_the_picked_song_out_of_the_open_playlist() {
    let mut s = in_playlist(&[]);
    let fx = command(&mut s, "remove");
    let [Edit::Remove { playlist, track }] = &edits(&fx)[..] else { panic!("{fx:?}") };
    assert_eq!((playlist.as_str(), track.uri.as_str()), (P, "spotify:track:1"));

    let edit = Edit::Remove { playlist: P.into(), track: track.clone() };
    reduce(&mut s, Action::Edited(edit));
    let left: Vec<&str> = s.tracks.items.iter().map(|t| t.uri.as_str()).collect();
    assert_eq!(left, ["spotify:track:0", "spotify:track:2"]);
    assert_eq!(s.tracks.total, 2);
    assert_eq!(s.playlists.items.iter().find(|p| p.uri == P).map(|p| p.track_count), Some(2));
    assert_eq!(s.notice, Some(("−", "Removed “t1” from Mix".into())));
}

#[test]
fn remove_in_liked_songs_unlikes_and_elsewhere_says_where_it_works() {
    let mut s = in_playlist(&[0, 1]);
    s.active_context = Some(model::LIKED_URI.into());
    assert!(matches!(edits(&command(&mut s, "remove"))[..], [Edit::Unlike(_)]));

    s.active_context = Some("spotify:album:a".into());
    assert!(edits(&command(&mut s, "remove")).is_empty());
    assert_eq!(s.last_error.as_deref(), Some("Open one of your playlists to remove a song."));
}

#[test]
fn save_takes_the_open_album_and_saving_twice_costs_nothing() {
    let mut s = in_playlist(&[]);
    s.active_context = Some("spotify:album:a".into());
    let fx = command(&mut s, "save");
    let [Edit::Save(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    let a = a.clone();
    assert_eq!(a.uri, "spotify:album:a");

    s.albums.absorb(page(vec![model::Album { uri: "spotify:album:b".into(), name: "B".into(), artist: String::new(), cover_url: None, track_count: None }], 1));
    reduce(&mut s, Action::Edited(Edit::Save(a)));
    assert_eq!(s.albums.items[0].uri, "spotify:album:a", "at the top, like Spotify's recent first");
    assert_eq!(s.albums.selected, 1, "the cursor stays on its album");
    s.editing.clear();
    assert!(edits(&command(&mut s, "save")).is_empty());
    assert!(s.notice.as_ref().is_some_and(|n| n.1.contains("already in your library")));
}

#[test]
fn a_save_is_remembered_with_the_albums_list_not_loaded() {
    let mut s = in_playlist(&[]);
    s.active_context = Some("spotify:album:a".into());
    let fx = command(&mut s, "save");
    let [Edit::Save(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    reduce(&mut s, Action::Edited(Edit::Save(a.clone())));
    assert!(s.albums.items.is_empty() && s.in_library("spotify:album:a"));
    assert!(edits(&command(&mut s, "save")).is_empty(), "known saved: 0 calls");

    let fx = command(&mut s, "usave");
    let [Edit::Unsave(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    reduce(&mut s, Action::Edited(Edit::Unsave(a.clone())));
    assert!(!s.in_library("spotify:album:a"));
    assert!(edits(&command(&mut s, "usave")).is_empty(), "known unsaved: 0 calls");
}

#[test]
fn a_check_answered_after_a_save_keeps_the_save() {
    let mut s = in_playlist(&[]);
    s.active_context = Some("spotify:album:a".into());
    let fx = command(&mut s, "save");
    let [Edit::Save(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    reduce(&mut s, Action::Edited(Edit::Save(a.clone())));
    reduce(&mut s, Action::CheckedSaved("spotify:album:a".into(), Some(false)));
    assert!(s.in_library("spotify:album:a"));
}

#[test]
fn save_and_follow_say_where_they_work() {
    let mut s = in_playlist(&[]);
    assert!(edits(&command(&mut s, "save")).is_empty());
    assert_eq!(s.last_error.as_deref(), Some("Open an album, or pick one on an artist page."));
    assert!(edits(&command(&mut s, "follow")).is_empty());
    assert_eq!(s.last_error.as_deref(), Some("Open an artist page to follow."));
}

#[test]
fn follow_on_an_artist_page_and_the_artists_list_follows() {
    let mut s = AppState::new();
    s.artists.absorb(page(vec![artist("spotify:artist:other")], 1));
    s.view = View::Artist(ArtistPage::new("spotify:artist:x".into(), "X".into()));
    let fx = command(&mut s, "follow");
    let [Edit::Follow(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    reduce(&mut s, Action::Edited(Edit::Follow(a.clone())));
    assert_eq!(s.artists.items[0].uri, "spotify:artist:x");
    assert_eq!(s.notice, Some(("✓", "Following X".into())));

    let fx = command(&mut s, "ufollow");
    let [Edit::Unfollow(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    reduce(&mut s, Action::Edited(Edit::Unfollow(a.clone())));
    assert_eq!(s.artists.items.len(), 1);
    assert_eq!(s.notice, Some(("✕", "Unfollowed X".into())));
}

#[test]
fn a_failed_edit_can_be_sent_again() {
    let mut s = in_playlist(&[7]);
    let sent = command(&mut s, "like").remove(0);
    reduce(&mut s, Action::PortFailed(sent, "network".into()));
    assert_eq!(edits(&command(&mut s, "like")).len(), 1);
}

#[test]
fn edit_commands_take_no_arguments() {
    let mut s = in_playlist(&[7]);
    assert!(edits(&command(&mut s, "like this")).is_empty());
    assert_eq!(s.last_error.as_deref(), Some("Usage: :like (no arguments)"));
}

#[test]
fn a_notice_fades_like_an_error_and_an_error_replaces_it() {
    let mut s = in_playlist(&[1]);
    command(&mut s, "like");
    assert!(s.notice.is_some());
    command(&mut s, "nope");
    assert!(s.notice.is_none() && s.last_error.is_some());

    command(&mut s, "like");
    s.error_at = Instant::now() - ERROR_TTL;
    reduce(&mut s, Action::Tick);
    assert!(s.notice.is_none());
}
