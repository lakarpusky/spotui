//! Library edits from the command line: `:like` `:save` `:follow` `:add`
//! `:remove`. One call each, none when the lists here already show it's done;
//! only what the user added can be removed.

use super::artist_page::{on_artist_page, release};
use super::*;
use crate::app::action::Edit;

const P: &str = "spotify:playlist:p";

fn edits(fx: &[Effect]) -> Vec<&Edit> {
    fx.iter().filter_map(|e| if let Effect::Edit(e) = e { Some(e) } else { None }).collect()
}

/// Playlist P open with tracks 0..3, track 1 picked; Liked Songs (`liked`) cached.
fn in_playlist(liked: &[usize]) -> AppState {
    let mut s = AppState::new();
    let liked_list =
        Paged { items: liked.iter().map(|&i| track(i)).collect(), total: liked.len() as u32, ..Default::default() };
    s.track_cache.put(model::LIKED_URI, &liked_list, Duration::ZERO, true);
    s.playlists.absorb(page(vec![Playlist { name: "Mix".into(), track_count: 3, ..playlist(P) }], 1));
    s.playlists.items.insert(
        0,
        Playlist {
            uri: model::LIKED_URI.into(),
            name: "Liked Songs".into(),
            track_count: liked.len() as u32,
            owned: true,
            version: None,
        },
    );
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
    let liked: Vec<&str> = s.track_cache.peek(model::LIKED_URI).unwrap().items.iter().map(|t| t.uri.as_str()).collect();
    assert_eq!(liked, ["spotify:track:1", "spotify:track:7"], "in place: opening it costs nothing");
    assert_eq!(s.notice, Some(("♥", "Liked “t1”".into())));
}

#[test]
fn liking_a_song_already_liked_costs_nothing() {
    let mut s = in_playlist(&[1]);
    assert!(edits(&command(&mut s, "like")).is_empty());
    assert_eq!(s.notice.as_ref().map(|n| n.1.as_str()), Some("“t1” is already in Liked Songs"));
}

#[test]
fn like_asks_first_when_liked_songs_isnt_all_here() {
    let mut s = in_playlist(&[]);
    // One of 80 loaded: the song could be further down.
    let part = Paged { items: vec![track(7)], total: 80, ..Default::default() };
    s.track_cache.put(model::LIKED_URI, &part, Duration::ZERO, true);
    let answer = |s: &mut AppState, row: usize, liked: Option<bool>| {
        s.tracks.selected = row;
        let uri = format!("spotify:track:{row}");
        let fx = command(s, "like");
        assert!(matches!(&fx[..], [Effect::CheckSaved { uri: asked }] if *asked == uri), "{fx:?}");
        reduce(s, Action::CheckedSaved(uri, liked))
    };
    assert!(answer(&mut s, 0, Some(true)).is_empty());
    assert_eq!(s.notice.as_ref().map(|n| n.1.as_str()), Some("“t0” is already in Liked Songs"));
    assert!(command(&mut s, "like").is_empty(), "known now: 0 calls");
    assert!(answer(&mut s, 1, None).is_empty(), "can't tell: nothing is written");
    assert!(matches!(edits(&answer(&mut s, 2, Some(false)))[..], [Edit::Like(t)] if t.uri == "spotify:track:2"));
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

/// The change `:remove` sends, if any; a playlist takes a second Enter.
fn removes(s: &mut AppState, line: &str) -> Option<Edit> {
    let fx = command(s, line);
    let fx = if s.confirm.is_some() { reduce(s, Action::SubmitCommand) } else { fx };
    edits(&fx).first().map(|&e| e.clone())
}

/// `:remove` sends nothing, not even a check, and says why.
fn refuses(s: &mut AppState, line: &str, why: &str) {
    let fx = command(s, line);
    assert!(fx.is_empty(), ":{line} {fx:?}");
    assert_eq!(s.last_error.as_deref(), Some(why), ":{line}");
}

fn album(uri: &str) -> model::Album {
    model::Album { uri: uri.into(), name: "B".into(), artist: String::new(), cover_url: None, track_count: None }
}

/// An artist page with the cursor on its only card, the album "a".
fn on_a_card() -> AppState {
    let mut s = on_artist_page(vec![release("a", model::ReleaseKind::Album)], 1);
    s.focus = Pane::Tracks;
    s
}

/// `:remove` sends nothing yet: the line stays open and asks for Enter.
fn asks(s: &mut AppState, line: &str, prompt: &str) {
    assert!(command(s, line).is_empty());
    assert_eq!(s.confirm.as_ref().map(|c| c.1.as_str()), Some(prompt));
    assert!(matches!(&s.overlay, Overlay::Command { input } if input == line), "still open, as typed");
}

#[test]
fn a_playlist_is_deleted_on_a_second_enter_with_the_line_still_open() {
    const CHILL: &str = "Press Enter again to delete “Chill”, or Esc to cancel.";
    let mut s = with_playlists();
    asks(&mut s, "remove chill", CHILL);
    let fx = reduce(&mut s, Action::SubmitCommand);
    assert!(matches!(edits(&fx)[..], [Edit::Remove(p)] if p.uri == "chill"));
    assert!(matches!(s.overlay, Overlay::None) && s.confirm.is_none(), "done: the line closes");

    for cancel in [Action::CloseOverlay, Action::CommandBackspace, Action::CommandInput('x')] {
        let mut s = with_playlists();
        asks(&mut s, "remove chill", CHILL);
        reduce(&mut s, cancel);
        assert!(s.confirm.is_none());
        assert!(edits(&reduce(&mut s, Action::SubmitCommand)).is_empty(), "called off");
    }
}

#[test]
fn a_pasted_name_is_confirmed_by_hand_not_by_the_paste() {
    for (gap, sent) in [(0, 0), (200, 1)] {
        let mut s = with_playlists();
        assert!(keyed(&mut s, "remove chill", &[0]).is_empty());
        reduce(&mut s, Action::KeyAfter(Duration::from_millis(gap)));
        assert_eq!(edits(&reduce(&mut s, Action::SubmitCommand)).len(), sent, "Enter after {gap} ms");
    }
}

#[test]
fn remove_takes_every_copy_of_the_song_out_of_an_own_playlist() {
    let mut s = in_playlist(&[]);
    s.tracks.items.push(track(1));
    s.tracks.total = 4;
    s.playlists.items[1].track_count = 4;
    s.playlist_lengths.put(P, Some(Duration::from_secs(720)));
    let Some(Edit::TakeOut { playlist, track }) = removes(&mut s, "remove") else { panic!("not sent") };
    assert_eq!((playlist.uri.as_str(), track.uri.as_str()), (P, "spotify:track:1"));

    reduce(&mut s, Action::Edited(Edit::TakeOut { playlist, track }));
    let left: Vec<&str> = s.tracks.items.iter().map(|t| t.uri.as_str()).collect();
    assert_eq!(left, ["spotify:track:0", "spotify:track:2"]);
    assert_eq!((s.tracks.total, s.tracks.selected, s.playlists.items[1].track_count), (2, 1, 2));
    assert_eq!(s.playlist_lengths.get(P), Some(&Some(Duration::from_secs(360))), "no call to read it again");
    assert_eq!(s.notice, Some(("−", "Removed “t1” from Mix".into())));
}

#[test]
fn songs_go_only_from_liked_songs_and_own_playlists() {
    let mut s = in_playlist(&[]);
    const NOT_YOURS: &str = "“t1” isn't in a list of yours here. Open Liked Songs or your own playlist to remove it.";
    s.playlists.items[1].owned = false;
    refuses(&mut s, "remove", NOT_YOURS);
    asks(&mut s, "remove mix", "Press Enter again to remove “Mix”, or Esc to cancel.");
    s.active_context = Some("spotui:search".into());
    refuses(&mut s, "remove", NOT_YOURS);
    s.active_context = Some(model::LIKED_URI.into());
    s.playback.track = Some(track(9));
    let sent = removes(&mut s, "remove");
    assert!(matches!(&sent, Some(Edit::Unlike(t)) if t.uri == "spotify:track:1"), "{sent:?}");
}

#[test]
fn remove_inside_an_album_takes_the_album_wherever_the_cursor_is() {
    let a = "spotify:album:a";
    for (selected, liked) in [(0, vec![]), (2, vec![2])] {
        let mut s = in_playlist(&liked);
        s.active_context = Some(a.into());
        s.tracks.selected = selected;
        s.saved.insert(a.into(), true);
        let Some(edit @ Edit::Unsave(_)) = removes(&mut s, "remove") else { panic!("the album, not the song") };
        assert_eq!(edit.uri(), a);
        reduce(&mut s, Action::Edited(edit));
        assert!(!s.in_library(a));
        assert!(command(&mut s, "remove").is_empty());
        assert!(s.last_error.as_deref().is_some_and(|m| m.contains("isn't in your albums")), "{:?}", s.last_error);
    }
}

#[test]
fn remove_inside_a_playlist_takes_the_playlist_only_when_its_known_to_be_empty() {
    let mut s = in_playlist(&[]);
    s.tracks = Paged::default();
    s.tracks.loading = true;
    refuses(&mut s, "remove", "Put the cursor on a song first.");
    reduce(&mut s, Action::PortFailed(Effect::FetchTracks { context: P.into(), offset: 0 }, "offline".into()));
    refuses(&mut s, "remove", "Put the cursor on a song first.");

    s.tracks.absorb(page(vec![], 0));
    asks(&mut s, "remove", "Press Enter again to delete “Mix”, or Esc to cancel.");
    assert!(matches!(edits(&reduce(&mut s, Action::SubmitCommand))[..], [Edit::Remove(p)] if p.uri == P));
}

#[test]
fn an_album_goes_only_if_saved() {
    let a = "spotify:album:a";
    let mut s = on_a_card();
    s.saved.insert(a.into(), false);
    refuses(&mut s, "remove", "“a” isn't in your albums, so there's nothing to remove.");
    s.saved.insert(a.into(), true);
    assert!(matches!(removes(&mut s, "remove"), Some(Edit::Unsave(x)) if x.uri == a));
    s.changing = false;

    // In the library list, the row under the cursor, and the next one takes its place.
    s.saved.clear();
    s.albums.absorb(page(vec![album(a), album("spotify:album:b"), album("spotify:album:c")], 3));
    s.albums.selected = 1;
    s.focus = Pane::Library;
    s.lib_mode = LibraryMode::Albums;
    let Some(edit @ Edit::Unsave(_)) = removes(&mut s, "remove") else { panic!("not sent") };
    assert_eq!(edit.uri(), "spotify:album:b");
    reduce(&mut s, Action::Edited(edit));
    assert_eq!(s.albums.items[s.albums.selected].uri, "spotify:album:c");
}

#[test]
fn an_album_nothing_here_knows_is_checked_first_and_goes_only_if_saved() {
    const A: &str = "spotify:album:a";
    let checked = |answer| {
        let mut s = on_a_card();
        let fx = command(&mut s, "remove");
        assert!(matches!(&fx[..], [Effect::CheckSaved { uri }] if uri == A), "{fx:?}");
        assert!(command(&mut s, "remove").is_empty(), "one at a time");
        let fx = reduce(&mut s, Action::CheckedSaved(A.into(), answer));
        (edits(&fx).len(), s)
    };
    assert_eq!(checked(Some(true)).0, 1);
    for (answer, why) in [
        (Some(false), "“a” isn't in your albums, so there's nothing to remove."),
        (None, "Couldn't check your library, so nothing was removed. Try again."),
    ] {
        let (sent, s) = checked(answer);
        assert_eq!((sent, s.last_error.as_deref(), s.changing), (0, Some(why), false));
    }

    // The page's own check is on its way: its answer serves.
    let mut s = on_a_card();
    s.checking.insert(A.into());
    assert!(command(&mut s, "remove").is_empty());
    assert_eq!(edits(&reduce(&mut s, Action::CheckedSaved(A.into(), Some(true)))).len(), 1);

    let mut s = on_a_card();
    let sent = command(&mut s, "remove").remove(0);
    reduce(&mut s, Action::PortFailed(sent, "limited".into()));
    assert!(matches!(command(&mut s, "remove")[..], [Effect::CheckSaved { .. }]), "a failed check can be asked again");
}

/// An album list, a followed artist and Liked Songs all loaded, with the
/// cursor on a song of Mix, which is none of them.
fn all_loaded() -> AppState {
    let mut s = in_playlist(&[1, 5]);
    let by =
        |uri: &str, name: &str, artist: &str| model::Album { name: name.into(), artist: artist.into(), ..album(uri) };
    s.albums.absorb(page(vec![by("a", "Lemonade", "Beyoncé"), by("b", "Hits", "Queen"), by("c", "hits", "Abba")], 3));
    s.artists.absorb(page(vec![artist("spotify:artist:x")], 1));
    s
}

#[test]
fn remove_by_kind_and_name_ignores_the_cursor() {
    for focus in [Pane::Library, Pane::Tracks] {
        for (line, uri) in [
            ("remove album:lemonade", "a"),
            ("remove Album: LEMONADE", "a"),
            ("remove artist:x", "spotify:artist:x"),
            ("remove song:t5", "spotify:track:5"),
            ("remove song:t2 in:mix", "spotify:track:2"),
        ] {
            let mut s = all_loaded();
            s.focus = focus;
            let sent = removes(&mut s, line);
            assert_eq!(sent.as_ref().map(|e| e.uri()), Some(uri), ":{line} {:?}", s.last_error);
            assert_eq!(matches!(sent, Some(Edit::TakeOut { .. })), line.contains("in:"), "Liked Songs unless in: says");
        }
    }
}

#[test]
fn a_name_not_found_or_shared_removes_nothing_and_says_so() {
    let mut s = all_loaded();
    for (line, why) in [
        ("remove album:Lemon", "“Lemon” isn't in your albums, so there's nothing to remove."),
        ("remove artist:Nas", "“Nas” isn't in the artists you follow, so there's nothing to remove."),
        ("remove song:t2", "“t2” isn't in Liked Songs, so there's nothing to remove."),
        ("remove song:t5 in:Mix", "“t5” isn't in Mix, so there's nothing to remove."),
        ("remove song:t5 in:Nope", "No playlist named “Nope”."),
        (
            "remove album:hits",
            "2 in your albums are named “hits” (by Queen; Abba). Put the cursor on one in the library, then :remove.",
        ),
        ("remove album:", "Usage: :remove album:<name>"),
        ("remove song: in:Mix", "Usage: :remove song:<name>, or song:<name> in:<playlist>"),
        ("remove song:t1 in:", "Usage: :remove song:<name>, or song:<name> in:<playlist>"),
    ] {
        refuses(&mut s, line, why);
    }
    s.playlists.items[1].owned = false;
    refuses(&mut s, "remove song:t2 in:Mix", "“Mix” isn't your playlist, so you can't remove its songs.");
}

#[test]
fn a_list_not_all_here_is_looked_through_once_then_answers() {
    let mut s = all_loaded();
    s.albums.total = 80;
    let fx = command(&mut s, "remove album:Lemonade");
    let [Effect::ReadAdded(lookup)] = &fx[..] else { panic!("a second one could be further on: {fx:?}") };
    assert!(command(&mut s, "remove artist:x").is_empty(), "one at a time");

    let all = crate::app::lookup::Listed::Albums(s.albums.items.clone());
    let fx = reduce(&mut s, Action::ReadAdded(lookup.clone(), all));
    assert!(matches!(edits(&fx)[..], [Edit::Unsave(a)] if a.uri == "a"));
    s.changing = false;
    refuses(&mut s, "remove album:Gone", "“Gone” isn't in your albums, so there's nothing to remove.");

    s.albums.total = 80;
    let sent = command(&mut s, "remove album:Gone").remove(0);
    reduce(&mut s, Action::PortFailed(sent, "offline".into()));
    assert_eq!(command(&mut s, "remove album:Gone").len(), 1, "a failed search can be asked again");
}

#[test]
fn nothing_leaves_the_lists_here_until_spotify_has_removed_it() {
    let counts = |s: &AppState| {
        let liked = s.track_cache.peek(model::LIKED_URI).map_or(0, |c| c.items.len());
        (s.albums.items.len(), s.artists.items.len(), s.playlists.items.len(), s.tracks.items.len(), liked)
    };
    for line in ["remove album:Lemonade", "remove artist:x", "remove Mix", "remove song:t5", "remove song:t2 in:Mix"] {
        let mut s = all_loaded();
        let before = counts(&s);
        let edit = removes(&mut s, line).unwrap_or_else(|| panic!(":{line} asks Spotify"));
        assert_eq!(counts(&s), before, ":{line} sent, not answered");
        reduce(&mut s, Action::PortFailed(Effect::Edit(edit.clone()), "offline".into()));
        assert_eq!(counts(&s), before, ":{line} refused by Spotify");
        reduce(&mut s, Action::Edited(edit));
        assert_ne!(counts(&s), before, ":{line} done by Spotify");
    }
}

#[test]
fn liked_songs_is_read_once_for_any_number_of_removals() {
    let mut s = in_playlist(&[]);
    s.track_cache.remove(model::LIKED_URI);
    let fx = command(&mut s, "remove song:t5");
    let [Effect::ReadAdded(lookup)] = &fx[..] else { panic!("{fx:?}") };
    let all = crate::app::lookup::Listed::Songs((0..788).map(track).collect());
    let mut fx = reduce(&mut s, Action::ReadAdded(lookup.clone(), all));
    for next in ["remove song:t700", "remove song:t9", "remove song:t5"] {
        let [Effect::Edit(edit @ Edit::Unlike(_))] = &fx[..] else { panic!("only the removal: {fx:?}") };
        reduce(&mut s, Action::Edited(edit.clone()));
        fx = command(&mut s, next);
    }
    assert!(fx.is_empty(), "t5 went first");
    assert_eq!(s.last_error.as_deref(), Some("“t5” isn't in Liked Songs, so there's nothing to remove."));
    assert_eq!(s.track_cache.peek(model::LIKED_URI).map(|c| c.total), Some(785));
    assert_eq!(s.active_context.as_deref(), Some(P), "what's open stays open");
}

#[test]
fn remove_alone_is_the_cursor_and_a_word_is_a_playlists_name() {
    let mut s = in_playlist(&[]);
    for word in ["song", "album", "artist", "playlist"] {
        refuses(&mut s, &format!("remove {word}"), &format!("No playlist named “{word}”."));
    }
    s.focus = Pane::Library;
    refuses(&mut s, "remove", "Liked Songs can't be removed.");
    s.lib_mode = LibraryMode::Albums;
    refuses(&mut s, "remove", "Put the cursor on what to remove first.");
    for gone in ["ulike", "usave", "ufollow"] {
        refuses(&mut s, gone, &format!("Unknown command: :{gone}"));
    }
}

#[test]
fn remove_takes_the_playlist_under_the_cursor_and_leaves_the_open_one() {
    let mut s = in_playlist(&[]);
    s.playlists.absorb(page(vec![Playlist { name: "Chill".into(), ..playlist("spotify:playlist:c") }], 3));
    s.focus = Pane::Library;
    s.playlists.selected = 2;
    let Some(edit @ Edit::Remove(_)) = removes(&mut s, "remove") else { panic!("not sent") };
    assert_eq!(edit.uri(), "spotify:playlist:c");
    assert!(removes(&mut s, "remove").is_none(), "already on its way");

    assert!(reduce(&mut s, Action::Edited(edit)).is_empty());
    assert_eq!((s.playlists.items.len(), s.playlists.total, s.playlists.selected), (2, 2, 1));
    assert_eq!(s.active_context.as_deref(), Some(P), "the open one stays");
    assert_eq!(s.notice, Some(("−", "Removed “Chill”".into())));
}

#[test]
fn removing_the_open_playlist_goes_back_to_liked_songs() {
    let mut s = in_playlist(&[7]);
    s.playing_context = Some(P.into());
    s.play_queue.absorb(page((0..3).map(track).collect(), 3));
    s.focus = Pane::Library;
    s.playlists.selected = 1;
    let Some(edit @ Edit::Remove(_)) = removes(&mut s, "remove") else { panic!("not sent") };
    assert_eq!(edit.uri(), P);

    reduce(&mut s, Action::Edited(edit));
    assert_eq!(s.active_context.as_deref(), Some(model::LIKED_URI));
    assert!(s.track_cache.peek(P).is_none());
    assert_eq!(s.play_queue.items.len(), 3, "what's playing goes on");
}

#[test]
fn remove_by_name_needs_one_full_match() {
    let mut s = in_playlist(&[]);
    let row = |uri: &str, name: &str| Playlist { name: name.into(), ..playlist(uri) };
    s.playlists.absorb(page(vec![row("a", "Playlist Prueba"), row("b", "Twin"), row("c", "twin")], 5));
    refuses(&mut s, "remove Prueba", "No playlist named “Prueba”.");
    refuses(&mut s, "remove liked songs", "Liked Songs can't be removed.");
    assert!(removes(&mut s, "remove twin").is_none());
    assert!(s.last_error.as_deref().is_some_and(|m| m.starts_with("2 playlists are named")));
    let sent = removes(&mut s, "remove playlist  PRUEBA");
    assert_eq!(sent.as_ref().map(|e| e.uri()), Some("a"), "any case, from any panel");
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
        assert_eq!(
            s.last_error.as_deref(),
            Some("Only the first command of a batch is sent. Type the next one by hand.")
        );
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
fn save_takes_the_open_album_and_saving_twice_costs_nothing() {
    let mut s = in_playlist(&[]);
    s.active_context = Some("spotify:album:a".into());
    let fx = command(&mut s, "save");
    let [Edit::Save(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    let a = a.clone();
    assert_eq!(a.uri, "spotify:album:a");

    s.albums.absorb(page(
        vec![model::Album {
            uri: "spotify:album:b".into(),
            name: "B".into(),
            artist: String::new(),
            cover_url: None,
            track_count: None,
        }],
        1,
    ));
    reduce(&mut s, Action::Edited(Edit::Save(a)));
    assert_eq!(s.albums.items[0].uri, "spotify:album:a", "at the top, like Spotify's recent first");
    assert_eq!(s.albums.selected, 1, "the cursor stays on its album");
    assert!(edits(&command(&mut s, "save")).is_empty());
    assert!(s.notice.as_ref().is_some_and(|n| n.1.contains("already in your library")));
}

#[test]
fn a_save_is_remembered_with_the_albums_list_not_loaded() {
    let mut s = on_a_card();
    let fx = command(&mut s, "save");
    let [Edit::Save(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    reduce(&mut s, Action::Edited(Edit::Save(a.clone())));
    assert!(s.albums.items.is_empty() && s.in_library("spotify:album:a"));
    assert!(edits(&command(&mut s, "save")).is_empty(), "known saved: 0 calls");

    let Some(edit @ Edit::Unsave(_)) = removes(&mut s, "remove") else { panic!("not sent") };
    reduce(&mut s, Action::Edited(edit));
    assert!(!s.in_library("spotify:album:a"));
    assert!(command(&mut s, "remove").is_empty(), "known unsaved: 0 calls");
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
fn follow_on_an_artist_page_and_the_artists_list_follows() {
    let mut s = AppState::new();
    s.artists.absorb(page(vec![artist("spotify:artist:other")], 1));
    s.view = View::Artist(ArtistPage::new("spotify:artist:x".into(), "X".into()));
    let fx = command(&mut s, "follow");
    let [Edit::Follow(a)] = &edits(&fx)[..] else { panic!("{fx:?}") };
    reduce(&mut s, Action::Edited(Edit::Follow(a.clone())));
    assert_eq!(s.artists.items[0].uri, "spotify:artist:x");
    assert_eq!(s.notice, Some(("✓", "Following X".into())));

    s.focus = Pane::Library;
    s.lib_mode = LibraryMode::Artists;
    s.artists.selected = 0;
    let Some(edit @ Edit::Unfollow(_)) = removes(&mut s, "remove") else { panic!("not sent") };
    reduce(&mut s, Action::Edited(edit));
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
    let calls =
        |fx: Vec<Effect>| fx.iter().filter(|e| matches!(e, Effect::Edit(_) | Effect::CreatePlaylist { .. })).count();
    assert_eq!(calls(command(&mut s, "new Trip")), 1);
    for line in ["new Trip 2", "like", "save", "follow", "add rock", "remove", "remove chill"] {
        assert_eq!(calls(command(&mut s, line)), 0, ":{line} while :new is on its way");
    }
    reduce(&mut s, Action::PortFailed(Effect::CreatePlaylist { name: "Trip".into() }, "offline".into()));
    assert_eq!(command(&mut s, "vol 40").len(), 1, "only library changes wait");
    assert_eq!(calls(command(&mut s, "like")), 1);
}

/// Liked Songs on Spotify, playing its last loaded song: 50 of 100.
fn playing_liked() -> (AppState, Vec<Track>) {
    let server: Vec<Track> = (0..100).map(track).collect();
    let mut s = AppState::new();
    s.active_context = Some(model::LIKED_URI.into());
    s.tracks.absorb(page(server[..50].to_vec(), 100));
    s.focus = Pane::Tracks;
    s.tracks.selected = 49;
    reduce(&mut s, Action::ActivateSelection);
    (s, server)
}

/// The song ends: Spotify answers with its list as it is now.
fn next_page_plays(s: &mut AppState, server: &[Track]) -> Option<String> {
    let at = fetched_tracks_at(&song_ends(s)).expect("the next page") as usize;
    let rest = page_at(server[at..].to_vec(), server.len() as u32, at as u32);
    let fx = reduce(s, Action::LoadedTracks(model::LIKED_URI.into(), rest));
    assert!(!s.play_queue.has_more());
    played(&fx).map(str::to_string)
}

#[test]
fn liking_and_removing_while_liked_songs_plays_neither_repeats_nor_skips_one() {
    let next = Some("spotify:track:50".to_string());
    let like = |s: &mut AppState, server: &mut Vec<Track>| {
        reduce(s, Action::Edited(Edit::Like(track(900))));
        server.insert(0, track(900));
    };
    let remove = |s: &mut AppState, server: &mut Vec<Track>, i: usize| {
        reduce(s, Action::Edited(Edit::Unlike(track(i))));
        server.retain(|t| t.uri != track(i).uri);
    };

    let (mut s, mut server) = playing_liked();
    like(&mut s, &mut server);
    assert_eq!(next_page_plays(&mut s, &server), next, "liked");

    let (mut s, mut server) = playing_liked();
    remove(&mut s, &mut server, 3);
    assert_eq!(next_page_plays(&mut s, &server), next, "removed");

    let (mut s, mut server) = playing_liked();
    like(&mut s, &mut server);
    remove(&mut s, &mut server, 900);
    assert_eq!(next_page_plays(&mut s, &server), next, "liked, then removed again");
}

#[test]
fn g_shows_a_song_liked_while_liked_songs_plays() {
    let (mut s, mut server) = playing_liked();
    let elsewhere = |s: &mut AppState| {
        reduce(s, Action::LoadedPlaylists(page(vec![playlist(P)], 1)));
        s.focus = Pane::Library;
        s.playlists.selected = 0;
        reduce(s, Action::ActivateSelection);
        assert_eq!(s.active_context.as_deref(), Some(P));
    };
    elsewhere(&mut s);
    reduce(&mut s, Action::Edited(Edit::Like(track(900))));
    server.insert(0, track(900));
    // The queue reads on while the other list is on screen.
    assert_eq!(next_page_plays(&mut s, &server).as_deref(), Some("spotify:track:50"));

    assert!(reduce(&mut s, Action::GoToPlaying).is_empty(), "no calls");
    let shown: Vec<&str> = s.tracks.items.iter().map(|t| t.uri.as_str()).collect();
    assert_eq!(shown, server.iter().map(|t| t.uri.as_str()).collect::<Vec<_>>(), "as Spotify has it");
    assert_eq!(s.tracks.items[s.tracks.selected].uri, "spotify:track:50", "cursor on the playing song");
}

/// Spotify's answer at `at`, from its list as it was when it answered.
fn answer(s: &mut AppState, list: &[Track], at: u32) -> Vec<Effect> {
    let rest = page_at(list[at as usize..].to_vec(), list.len() as u32, at);
    reduce(s, Action::LoadedTracks(model::LIKED_URI.into(), rest))
}

#[test]
fn a_change_while_the_next_page_loads_neither_repeats_nor_skips_a_song() {
    let before: Vec<Track> = (0..100).map(track).collect();
    let mut liked = before.clone();
    liked.insert(0, track(900));
    let removed = |i: usize| before.iter().filter(|t| t.uri != track(i).uri).cloned().collect::<Vec<_>>();
    // The last one isn't loaded yet, so only the page on its way holds it.
    let changes =
        [(Edit::Like(track(900)), liked), (Edit::Unlike(track(3)), removed(3)), (Edit::Unlike(track(70)), removed(70))];
    for (edit, after) in changes {
        for playing_on in [true, false] {
            let (mut s, _) = playing_liked();
            let asked = if playing_on {
                song_ends(&mut s)
            } else {
                reduce(&mut s, Action::MoveSelection(1));
                settle(&mut s)
            };
            let at = fetched_tracks_at(&asked).expect("the next page");
            reduce(&mut s, Action::Edited(edit.clone()));

            let again = answer(&mut s, &before, at);
            assert_eq!(played(&again), None, "{edit:?}: not from the old page");
            let at = fetched_tracks_at(&again).expect("read again");
            assert_eq!(again.len(), 1, "one call");
            let fx = answer(&mut s, &after, at);
            if playing_on {
                assert_eq!(played(&fx), Some("spotify:track:50"), "{edit:?}");
            }
            let uris = |list: &[Track]| list.iter().map(|t| t.uri.clone()).collect::<Vec<_>>();
            assert_eq!(uris(&s.tracks.items), uris(&after), "{edit:?}: on screen as Spotify has it");
            assert!(!s.tracks.loading && !s.play_queue.loading);
        }
    }
}

#[test]
fn g_doesnt_bring_back_the_playing_song_once_removed() {
    let (mut s, _) = playing_liked();
    reduce(&mut s, Action::LoadedPlaylists(page(vec![playlist(P)], 1)));
    reduce(&mut s, Action::Edited(Edit::Unlike(track(49))));
    open(&mut s, 0);
    reduce(&mut s, Action::GoToPlaying);
    open(&mut s, 0);

    let kept = s.track_cache.peek(model::LIKED_URI).expect("Liked Songs in memory");
    assert!(kept.items.iter().all(|t| t.uri != track(49).uri));
}

#[test]
fn library_lists_follow_an_edit_made_while_they_load_or_are_empty() {
    let album = |i: usize| model::Album {
        uri: format!("spotify:album:{i}"),
        name: format!("a{i}"),
        artist: String::new(),
        cover_url: None,
        track_count: None,
    };
    let mut s = AppState::new();
    s.lib_mode = LibraryMode::Albums;
    reduce(&mut s, Action::LoadedAlbums(page(vec![], 0)));
    reduce(&mut s, Action::Edited(Edit::Save(album(1))));
    assert_eq!(s.albums.items.len(), 1, "into the empty list on screen");

    let mut s = AppState::new();
    reduce(&mut s, Action::LoadedAlbums(page((0..50).map(album).collect(), 80)));
    s.albums.loading = true;
    reduce(&mut s, Action::Edited(Edit::Unsave(album(3))));
    assert_eq!(s.albums.items.len(), 49, "gone at once");
    // The page on its way starts one row off now.
    let fx = reduce(&mut s, Action::LoadedAlbums(page_at((50..80).map(album).collect(), 80, 50)));
    assert!(matches!(fx[..], [Effect::FetchAlbums { offset: 49 }]), "{fx:?}");
    assert_eq!(s.albums.items.len(), 49);
}

#[test]
fn logging_out_waits_for_a_change_on_its_way() {
    let mut s = in_playlist(&[]);
    command(&mut s, "like");
    command(&mut s, "logout");
    assert!(s.logout && !s.should_quit, "the like would be lost");
    reduce(&mut s, Action::Edited(Edit::Like(track(1))));
    reduce(&mut s, Action::Tick);
    assert!(s.should_quit);
}

#[test]
fn quitting_waits_for_a_change_on_its_way_but_not_for_long() {
    let quits = |then: fn(&mut AppState)| {
        let mut s = in_playlist(&[]);
        command(&mut s, "like");
        command(&mut s, "q");
        reduce(&mut s, Action::Tick);
        assert!(!s.should_quit, "the like would be lost");
        then(&mut s);
        reduce(&mut s, Action::Tick);
        s.should_quit
    };
    assert!(quits(|s| drop(reduce(s, Action::Edited(Edit::Like(track(1)))))), "it went through");
    assert!(quits(|s| drop(reduce(s, Action::Quit))), "asked twice");
    assert!(!quits(|s| drop(reduce(s, Action::Terminate))), "a signal isn't asking twice");
    assert!(quits(|s| s.quitting = s.quitting.map(|t| t - Duration::from_secs(5))), "no answer");

    let mut s = in_playlist(&[]);
    reduce(&mut s, Action::Quit);
    assert!(s.should_quit, "nothing to wait for");
}
