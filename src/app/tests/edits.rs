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

/// The uri `:remove` asks Spotify to drop, if it asks.
fn removes(s: &mut AppState, line: &str) -> Option<String> {
    match &edits(&command(s, line))[..] {
        [Edit::Remove(p)] => Some(p.uri.clone()),
        [] => None,
        other => panic!("{other:?}"),
    }
}

#[test]
fn remove_takes_the_playlist_under_the_cursor_and_leaves_the_open_one() {
    let mut s = in_playlist(&[]);
    s.playlists.absorb(page(vec![Playlist { name: "Chill".into(), ..playlist("spotify:playlist:c") }], 3));
    s.focus = Pane::Library;
    s.playlists.selected = 2;
    let fx = command(&mut s, "remove");
    let [Edit::Remove(p)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    assert_eq!(p.uri, "spotify:playlist:c");
    assert_eq!(removes(&mut s, "remove"), None, "already on its way");

    assert!(reduce(&mut s, Action::Edited(Edit::Remove(p.clone()))).is_empty());
    assert_eq!((s.playlists.items.len(), s.playlists.total, s.playlists.selected), (2, 2, 1));
    assert_eq!(s.active_context.as_deref(), Some(P), "the open one stays");
    assert_eq!(s.notice, Some(("−", "Removed “Chill”".into())));
}

#[test]
fn remove_inside_a_playlist_takes_it_and_goes_back_to_liked_songs() {
    let mut s = in_playlist(&[7]);
    s.playing_context = Some(P.into());
    s.play_queue.absorb(page((0..3).map(track).collect(), 3));
    let fx = command(&mut s, "remove");
    let [Edit::Remove(p)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    assert_eq!(p.uri, P);

    reduce(&mut s, Action::Edited(Edit::Remove(p.clone())));
    assert_eq!(s.active_context.as_deref(), Some(model::LIKED_URI));
    assert!(s.track_cache.peek(P).is_none());
    assert_eq!(s.play_queue.items.len(), 3, "what's playing goes on");
}

#[test]
fn remove_by_name_needs_one_full_match() {
    let mut s = in_playlist(&[]);
    let row = |uri: &str, name: &str| Playlist { name: name.into(), ..playlist(uri) };
    s.playlists.absorb(page(vec![row("a", "Playlist Prueba"), row("b", "Twin"), row("c", "twin")], 5));
    s.focus = Pane::NowPlaying;
    assert_eq!(removes(&mut s, "remove playlist"), None);
    assert_eq!(s.last_error.as_deref(), Some("No playlist named “playlist”."), "part of a name isn't enough");
    assert_eq!(removes(&mut s, "remove twin"), None);
    assert!(s.last_error.as_deref().is_some_and(|m| m.starts_with("2 playlists are named")));
    assert_eq!(removes(&mut s, "remove playlist  PRUEBA").as_deref(), Some("a"), "any case, from any panel");
}

/// Playlist P open on track 1, with Chill (2 min), Chile and Rock beside it.
fn with_playlists() -> AppState {
    let mut s = in_playlist(&[]);
    let row = |uri: &str, name: &str| Playlist { name: name.into(), ..playlist(uri) };
    s.playlists.absorb(page(vec![row("chill", "Chill"), row("chile", "Chile"), row("rock", "Rock")], 5));
    s.playlist_lengths.put("chill", Some(Duration::from_secs(120)));
    s
}

#[test]
fn add_puts_the_song_under_the_cursor_in_the_named_playlist() {
    let mut s = with_playlists();
    s.playback.track = Some(track(9));
    let fx = command(&mut s, "add CHILL");
    let [Edit::Add { playlist, track }] = &edits(&fx)[..] else { panic!("{fx:?}") };
    assert_eq!((playlist.uri.as_str(), track.uri.as_str()), ("chill", "spotify:track:1"), "not the one playing");

    let edit = Edit::Add { playlist: playlist.clone(), track: track.clone() };
    assert!(reduce(&mut s, Action::Edited(edit)).is_empty());
    assert_eq!(s.playlists.items.iter().find(|p| p.uri == "chill").map(|p| p.track_count), Some(1));
    assert_eq!(s.playlist_lengths.get("chill"), Some(&Some(Duration::from_secs(300))), "no call to read it again");
    assert_eq!(s.notice, Some(("+", "Added “t1” to Chill".into())));

}

#[test]
fn add_that_finds_the_song_there_changes_nothing_and_says_so() {
    let mut s = with_playlists();
    let Some(Effect::Edit(edit)) = command(&mut s, "add chill").into_iter().next() else { panic!("not sent") };
    assert!(reduce(&mut s, Action::AlreadyAdded(edit)).is_empty());
    assert_eq!(s.notice, Some(("+", "“t1” is already in Chill".into())));
    assert_eq!(s.playlists.items.iter().find(|p| p.uri == "chill").map(|p| p.track_count), Some(0));
    assert_eq!(edits(&command(&mut s, "add chill")).len(), 1, "asked again, checked again");
}

/// `:<line>` and Enter, each key coming after the next of `gaps` (ms), in turn.
fn keyed(s: &mut AppState, line: &str, gaps: &[u64]) -> Vec<Effect> {
    let mut gaps = gaps.iter().cycle().map(|&ms| Action::KeyAfter(Duration::from_millis(ms)));
    reduce(s, Action::OpenCommand);
    for c in line.chars() {
        reduce(s, gaps.next().unwrap());
        reduce(s, Action::CommandInput(c));
    }
    reduce(s, gaps.next().unwrap());
    reduce(s, Action::SubmitCommand)
}

#[test]
fn a_batch_of_any_length_sends_one_change_with_no_wait_to_outlast() {
    // Keys at once, evenly spaced, mixed to look slower, and a long pause
    // before each line.
    for gaps in [&[0][..], &[10], &[35], &[0, 25, 25], &[5000, 0, 0, 0, 0, 0, 0, 0, 0, 0]] {
        let mut s = with_playlists();
        let mut sent = 0;
        for i in 0..1000 {
            s.tracks.selected = i % 3;
            for fx in keyed(&mut s, if i % 2 == 0 { "add chill" } else { "like" }, gaps) {
                let Effect::Edit(edit) = fx else { continue };
                sent += 1;
                // Answered at once, the best case for a script.
                reduce(&mut s, Action::Edited(edit));
            }
        }
        assert_eq!(sent, 1, "{gaps:?}");
        assert_eq!(s.last_error.as_deref(), Some("Only the first command of a batch is sent. Type the next one by hand."));
    }
}

#[test]
fn typed_by_hand_changes_follow_each_other_with_no_wait() {
    let mut s = with_playlists();
    keyed(&mut s, "add chill", &[0]);
    s.changing = false;
    // A fast typist, rolling some keys together.
    for i in 0..3 {
        s.tracks.selected = i;
        let fx = keyed(&mut s, "like", &[60, 8, 70]);
        let Some(Effect::Edit(edit)) = fx.into_iter().next() else { panic!("like {i} not sent") };
        reduce(&mut s, Action::Edited(edit));
    }
}

#[test]
fn nothing_goes_out_while_a_change_is_on_its_way() {
    let mut s = with_playlists();
    let sent = command(&mut s, "add chill").remove(0);
    for i in [0, 2, 1] {
        s.tracks.selected = i;
        assert!(edits(&command(&mut s, "add rock")).is_empty());
        assert_eq!(s.last_error.as_deref(), Some("One change at a time: the last one is still on its way."));
    }
    let Effect::Edit(edit) = sent else { panic!("{sent:?}") };
    reduce(&mut s, Action::Edited(edit));
    assert_eq!(edits(&command(&mut s, "add rock")).len(), 1);
}

#[test]
fn add_takes_the_start_of_a_name_when_only_one_fits() {
    let mut s = with_playlists();
    for (line, says) in [
        ("add chi", "Which one? Chill, Chile"),
        ("add nope", "No playlist starts with “nope”."),
        ("add liked", "Use :like to add to Liked Songs."),
        ("add", "Usage: :add <playlist name>"),
    ] {
        assert!(edits(&command(&mut s, line)).is_empty());
        assert_eq!(s.last_error.as_deref(), Some(says));
    }
    assert!(matches!(edits(&command(&mut s, "add ro"))[..], [Edit::Add { playlist, .. }] if playlist.uri == "rock"));
}

#[test]
fn add_needs_a_song_under_the_cursor_that_isnt_there_yet() {
    let mut s = with_playlists();
    assert!(edits(&command(&mut s, "add mix")).is_empty(), "picked out of Mix itself");
    assert_eq!(s.notice.as_ref().map(|n| n.1.as_str()), Some("“t1” is already in Mix"));

    s.playback.track = Some(track(9));
    s.focus = Pane::Library;
    assert!(edits(&command(&mut s, "add rock")).is_empty(), "the one playing isn't a pick");
    assert_eq!(s.last_error.as_deref(), Some("Put the cursor on a song first."));
}

#[test]
fn remove_never_touches_songs_or_liked_songs() {
    let mut s = in_playlist(&[0, 1]);
    s.active_context = Some(model::LIKED_URI.into());
    for line in ["remove", "remove liked songs"] {
        assert_eq!(removes(&mut s, line), None);
        assert_eq!(s.last_error.as_deref(), Some("Liked Songs can't be removed."));
    }
    s.active_context = Some("spotify:album:a".into());
    assert_eq!(removes(&mut s, "remove"), None);
    s.focus = Pane::Library;
    s.lib_mode = LibraryMode::Artists;
    assert_eq!(removes(&mut s, "remove"), None);
    assert_eq!(s.last_error.as_deref(), Some("Pick one of your playlists, or open it."));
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
fn a_run_of_different_changes_sends_only_the_first() {
    let mut s = with_playlists();
    let calls = |fx: Vec<Effect>| {
        fx.iter().filter(|e| matches!(e, Effect::Edit(_) | Effect::CreatePlaylist { .. })).count()
    };
    assert_eq!(calls(command(&mut s, "new Trip")), 1);
    for line in ["new Trip 2", "like", "ulike", "save", "usave", "follow", "ufollow", "add rock", "remove", "remove chill"] {
        assert_eq!(calls(command(&mut s, line)), 0, ":{line} while :new is on its way");
    }
    reduce(&mut s, Action::PortFailed(Effect::CreatePlaylist { name: "Trip".into() }, "offline".into()));
    assert_eq!(command(&mut s, "vol 40").len(), 1, "only library changes wait");
    assert_eq!(calls(command(&mut s, "like")), 1);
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
