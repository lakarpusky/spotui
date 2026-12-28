//! Play queue, next/previous, shuffle, repeat, failures and reconnects.

use super::*;

fn reloaded(effects: &[Effect]) -> Option<(&str, u32, bool)> {
    effects.iter().find_map(|e| match e {
        Effect::Play { track, position_ms, paused, .. } => Some((track.as_str(), *position_ms, *paused)),
        _ => None,
    })
}

/// Both tries of the current song fail.
fn fail_current(s: &mut AppState) -> Vec<Effect> {
    let playing = s.playback.track.as_ref().unwrap().uri.clone();
    reduce(s, Action::PlaybackFailed(playing.clone(), "track unavailable".into()));
    reduce(s, Action::PlaybackFailed(playing, "track unavailable".into()))
}

#[test]
fn a_failed_song_is_tried_once_more_where_it_was_before_its_skipped() {
    let mut s = state_with(3, 3, 0);
    s.playback.progress = Duration::from_secs(40);
    let fail = |s: &mut AppState| reduce(s, Action::PlaybackFailed(track(0).uri, "x".into()));
    assert_eq!(reloaded(&fail(&mut s)), Some(("spotify:track:0", 40_000, true)));
    assert!(s.last_error.is_none());
    // Playing for a while doesn't earn it a third, or it could go round for ever.
    reduce(&mut s, Action::PlayerAt(track(0).uri, Duration::from_secs(41)));
    assert_eq!(played(&fail(&mut s)), Some("spotify:track:1"));
}

#[test]
fn advance_plays_next_track() {
    let mut s = state_with(3, 3, 0);
    let fx = song_ends(&mut s);
    assert_eq!(played(&fx), Some("spotify:track:1"));
}

#[test]
fn advance_stops_at_end_with_repeat_off() {
    let mut s = state_with(3, 3, 2);
    s.playback.is_playing = true;
    let fx = song_ends(&mut s);
    assert!(fx.is_empty());
    assert!(!s.playback.is_playing);
}

#[test]
fn advance_replays_with_repeat_track() {
    let mut s = state_with(3, 3, 1);
    s.playback.repeat = RepeatMode::Track;
    let fx = song_ends(&mut s);
    assert_eq!(played(&fx), Some("spotify:track:1"));
}

#[test]
fn advance_wraps_with_repeat_context() {
    let mut s = state_with(3, 3, 2);
    s.playback.repeat = RepeatMode::Context;
    let fx = song_ends(&mut s);
    assert_eq!(played(&fx), Some("spotify:track:0"));
}

#[test]
fn advance_across_page_boundary_fetches_then_plays() {
    let mut s = state_with(3, 5, 2);
    let fx = song_ends(&mut s);
    assert_eq!(fetched_tracks_at(&fx), Some(3));
    assert!(s.pending_advance);

    let fx = reduce(&mut s, Action::LoadedTracks(CTX.into(), page_at(vec![track(3), track(4)], 5, 3)));
    assert_eq!(played(&fx), Some("spotify:track:3"));
    assert!(!s.pending_advance);
}

#[test]
fn previous_goes_back_in_one_press_even_mid_track() {
    let mut s = state_with(3, 3, 1);
    s.playback.progress = Duration::from_secs(90);
    let fx = reduce(&mut s, Action::Previous);
    assert_eq!(played(&fx), Some("spotify:track:0"));
}

#[test]
fn previous_on_first_track_does_nothing() {
    let mut s = state_with(3, 3, 0);
    s.playback.progress = Duration::from_secs(30);
    let fx = reduce(&mut s, Action::Previous);
    assert!(fx.is_empty());
    assert_eq!(s.playback.progress, Duration::from_secs(30));
}

#[test]
fn shuffle_order_is_a_permutation_with_current_first() {
    let mut s = state_with(20, 20, 7);
    reduce(&mut s, Action::ToggleShuffle);
    assert_eq!(s.shuffle_order[0], 7);
    let mut sorted = s.shuffle_order.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..20).collect::<Vec<_>>());
}

#[test]
fn shuffle_order_is_really_random() {
    let order = |seed: u64| {
        let mut s = state_with(20, 20, 0);
        s.rng = seed;
        reduce(&mut s, Action::ToggleShuffle);
        s.shuffle_order
    };
    assert_ne!(order(1), order(2), "a new seed, a new order");
    let seconds: std::collections::HashSet<usize> = (0..200).map(|seed| order(seed)[1]).collect();
    assert!(seconds.len() >= 15, "the song after the first can be any: {seconds:?}");
}

#[test]
fn a_page_loaded_while_shuffling_joins_what_is_to_come() {
    let mut s = state_with(5, 10, 0);
    reduce(&mut s, Action::ToggleShuffle);
    reduce(&mut s, Action::Next);
    reduce(&mut s, Action::Next);
    let heard = s.shuffle_order[..=s.shuffle_cursor].to_vec();

    reduce(&mut s, Action::LoadedTracks(CTX.into(), page_at((5..10).map(track).collect(), 10, 5)));
    assert_eq!(s.shuffle_order[..heard.len()], heard[..], "what played stays");
    let mut all = s.shuffle_order.clone();
    all.sort_unstable();
    assert_eq!(all, (0..10).collect::<Vec<_>>());
    assert_eq!(s.queue.len(), 7, "Next: counts the new songs");

    let fx = reduce(&mut s, Action::Previous);
    assert_eq!(played(&fx), Some(format!("spotify:track:{}", heard[1]).as_str()));
}

#[test]
fn shuffle_advance_follows_order() {
    let mut s = state_with(10, 10, 0);
    reduce(&mut s, Action::ToggleShuffle);
    let expected = format!("spotify:track:{}", s.shuffle_order[1]);
    let fx = song_ends(&mut s);
    assert_eq!(played(&fx), Some(expected.as_str()));
}

#[test]
fn shuffle_next_follows_order() {
    let mut s = state_with(10, 10, 0);
    reduce(&mut s, Action::ToggleShuffle);
    for i in 1..4 {
        let expected = format!("spotify:track:{}", s.shuffle_order[i]);
        let fx = reduce(&mut s, Action::Next);
        assert_eq!(played(&fx), Some(expected.as_str()), "press {i}");
    }
}

#[test]
fn shuffle_previous_returns_to_the_song_heard_before() {
    let mut s = state_with(10, 10, 0);
    reduce(&mut s, Action::ToggleShuffle);
    let heard = |i: usize, s: &AppState| format!("spotify:track:{}", s.shuffle_order[i]);
    reduce(&mut s, Action::Next);
    reduce(&mut s, Action::Next);
    let fx = reduce(&mut s, Action::Previous);
    assert_eq!(played(&fx), Some(heard(1, &s).as_str()));
    let fx = reduce(&mut s, Action::Previous);
    assert_eq!(played(&fx), Some(heard(0, &s).as_str()));
    assert!(played(&reduce(&mut s, Action::Previous)).is_none(), "nothing before the first");
}

#[test]
fn next_up_shows_what_will_really_play() {
    let mut s = state_with(10, 10, 0);
    let first = |s: &AppState| s.queue.first().map(|t| t.uri.clone());
    reduce(&mut s, Action::ToggleShuffle);
    let shuffled = format!("spotify:track:{}", s.shuffle_order[1]);
    assert_eq!(first(&s).as_deref(), Some(shuffled.as_str()), "shuffle order");
    let fx = reduce(&mut s, Action::Next);
    assert_eq!(played(&fx), Some(shuffled.as_str()), "and that's what Next plays");

    let after = format!("spotify:track:{}", s.shuffle_order[2]);
    reduce(&mut s, Action::CycleRepeat); // all
    reduce(&mut s, Action::CycleRepeat); // one
    assert_eq!(first(&s).as_deref(), Some(after.as_str()), "repeat one still names where n goes");
}

#[test]
fn repeat_all_shows_the_list_starting_over_at_its_end() {
    let mut s = state_with(3, 3, 2);
    reduce(&mut s, Action::CycleRepeat);
    assert_eq!(s.queue.first().map(|t| t.uri.as_str()), Some("spotify:track:0"));
}

#[test]
fn stale_tracks_page_is_ignored() {
    let mut s = state_with(3, 3, 0);
    reduce(&mut s, Action::LoadedTracks("spotify:playlist:other".into(), page(vec![track(9)], 1)));
    assert_eq!(s.tracks.items.len(), 3);
}

#[test]
fn stale_tracks_page_is_ignored_during_pending_advance() {
    let mut s = state_with(3, 5, 2);
    song_ends(&mut s);
    assert!(s.pending_advance);
    s.active_context = Some("spotify:playlist:other".into());
    s.tracks = Default::default();
    let fx = reduce(&mut s, Action::LoadedTracks(CTX.into(), page_at(vec![track(3), track(4)], 5, 3)));
    assert!(s.tracks.items.is_empty(), "the page belongs to the queue, not the list on screen");
    assert_eq!(played(&fx), Some("spotify:track:3"));
}

#[test]
fn playback_stops_after_three_tracks_fail_in_a_row() {
    let mut s = state_with(5, 5, 0);
    s.playback.is_playing = true;
    assert_eq!(played(&fail_current(&mut s)), Some("spotify:track:1"));
    assert_eq!(played(&fail_current(&mut s)), Some("spotify:track:2"));
    assert!(fail_current(&mut s).is_empty(), "third failure stops");
    assert!(!s.playback.is_playing);
    assert!(s.last_error.as_deref().is_some_and(|e| e.contains("connection")));
}

#[test]
fn a_dropped_stream_resumes_the_track_where_it_stopped() {
    let mut s = state_with(5, 5, 2);
    s.playback.is_playing = true;
    s.playback.progress = Duration::from_secs(42);
    s.last_sync = Instant::now();
    reduce(&mut s, Action::Connection(Connection::Reconnecting));
    assert!(!s.playback.is_playing, "the bar holds still while down");
    let held = s.playback.progress;
    let fx = reduce(&mut s, Action::Connection(Connection::Online));
    assert_eq!(reloaded(&fx), Some(("spotify:track:2", held.as_millis() as u32, false)));
    assert!(s.playback.is_playing);
}

#[test]
fn a_paused_track_reloads_paused_after_a_drop() {
    let mut s = state_with(5, 5, 2);
    s.playback.progress = Duration::from_secs(10);
    reduce(&mut s, Action::Connection(Connection::Reconnecting));
    reduce(&mut s, Action::Connection(Connection::Offline("no network".into())));
    let fx = reduce(&mut s, Action::Connection(Connection::Online));
    assert_eq!(reloaded(&fx), Some(("spotify:track:2", 10_000, true)));
    assert!(!s.playback.is_playing);
}

#[test]
fn a_track_started_while_offline_plays_once_reconnected() {
    let mut s = state_with(5, 5, 0);
    reduce(&mut s, Action::Connection(Connection::Offline("no network".into())));
    assert!(played(&reduce(&mut s, Action::Next)).is_none(), "nothing to play on");
    let fx = reduce(&mut s, Action::Connection(Connection::Online));
    assert_eq!(reloaded(&fx), Some(("spotify:track:1", 0, false)));
}

#[test]
fn failures_while_offline_dont_skip() {
    let mut s = state_with(5, 5, 0);
    reduce(&mut s, Action::Connection(Connection::Reconnecting));
    let fx = fail_current(&mut s);
    assert!(fx.is_empty());
    assert_eq!(s.playback.track.as_ref().map(|t| t.uri.as_str()), Some("spotify:track:0"));
}

#[test]
fn a_finished_track_resets_the_failure_count() {
    let mut s = state_with(6, 6, 0);
    fail_current(&mut s);
    fail_current(&mut s);
    song_ends(&mut s);
    assert!(played(&fail_current(&mut s)).is_some(), "count started over");
}

#[test]
fn g_shows_the_playing_list_from_the_queue_without_calls() {
    let mut s = state_with(5, 5, 3);
    s.playlists.absorb(page(vec![playlist(CTX)], 1));
    s.active_context = Some("spotify:playlist:other".into());
    s.tracks = Paged { items: vec![track(9)], total: 1, ..Default::default() };
    s.focus = Pane::Library;

    let fx = reduce(&mut s, Action::GoToPlaying);
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(s.active_context.as_deref(), Some(CTX));
    assert_eq!(s.tracks.items.len(), 5);
    assert_eq!(s.tracks.selected, 3, "cursor on the playing song");
    assert_eq!(s.focus, Pane::Tracks);
}

#[test]
fn browsing_another_list_keeps_playing_the_queue() {
    let other = "spotify:playlist:other";
    let mut s = state_with(3, 3, 0);
    s.playlists.absorb(page(vec![playlist(other)], 1));
    s.focus = Pane::Library;
    reduce(&mut s, Action::ActivateSelection);
    reduce(&mut s, Action::LoadedTracks(other.into(), page(vec![track(10), track(11)], 2)));
    assert_eq!(s.tracks.items.len(), 2, "the other list is on screen");

    assert_eq!(played(&song_ends(&mut s)), Some("spotify:track:1"));
    assert_eq!(played(&reduce(&mut s, Action::Next)), Some("spotify:track:2"));
    assert_eq!(played(&reduce(&mut s, Action::Previous)), Some("spotify:track:1"));
}

#[test]
fn playing_from_a_list_makes_it_the_queue() {
    let other = "spotify:playlist:other";
    let mut s = state_with(3, 3, 0);
    s.active_context = Some(other.into());
    s.tracks = Default::default();
    s.tracks.absorb(page(vec![track(10), track(11)], 2));
    s.focus = Pane::Tracks;
    reduce(&mut s, Action::ActivateSelection);
    assert_eq!(s.playing_context.as_deref(), Some(other));
    assert_eq!(played(&song_ends(&mut s)), Some("spotify:track:11"));
}

#[test]
fn picking_an_unavailable_song_says_so_and_leaves_the_current_one_playing() {
    let mut s = state_with(3, 3, 0);
    s.playback.is_playing = true;
    s.tracks.items[1].playable = false;
    s.tracks.selected = 1;
    assert!(reduce(&mut s, Action::ActivateSelection).is_empty());
    assert!(s.last_error.is_some());
    assert_eq!(s.playback.track.as_ref().map(|t| t.uri.as_str()), Some("spotify:track:0"));
    assert!(s.playback.is_playing);
}

#[test]
fn a_song_in_the_list_twice_plays_on_from_the_copy_that_was_playing() {
    // Songs 1 2 1 3, started on the second 1.
    let mut s = state_with(0, 0, 0);
    s.tracks.absorb(page([1, 2, 1, 3].map(track).to_vec(), 4));
    s.focus = Pane::Tracks;
    s.tracks.selected = 2;
    assert_eq!(played(&reduce(&mut s, Action::ActivateSelection)), Some("spotify:track:1"));
    assert_eq!(s.queue.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["t3"], "what's next");

    s.tracks.selected = 0;
    reduce(&mut s, Action::GoToPlaying);
    assert_eq!(s.tracks.selected, 2, "g goes to the copy playing");

    assert_eq!(played(&reduce(&mut s, Action::Previous)), Some("spotify:track:2"));
    assert_eq!(played(&song_ends(&mut s)), Some("spotify:track:1"));
    assert_eq!(played(&song_ends(&mut s)), Some("spotify:track:3"));
    assert!(song_ends(&mut s).is_empty(), "the end");
}

#[test]
fn repeat_all_goes_round_shuffled_or_not_and_n_does_too() {
    for shuffle in [false, true] {
        for next in [song_ends, |s: &mut AppState| reduce(s, Action::Next)] {
            let mut s = state_with(4, 4, 0);
            reduce(&mut s, Action::CycleRepeat);
            if shuffle {
                reduce(&mut s, Action::ToggleShuffle);
            }
            let mut heard = Vec::new();
            for _ in 0..12 {
                let shown = s.queue.first().map(|t| t.uri.clone());
                let fx = next(&mut s);
                assert_eq!(played(&fx), shown.as_deref(), "what Next shows is what plays");
                heard.push(shown.unwrap());
            }
            assert_eq!(heard[..4], heard[4..8], "shuffle {shuffle}");
            let each: std::collections::HashSet<_> = heard[4..8].iter().collect();
            assert_eq!(each.len(), 4, "every song once a round: {heard:?}");
        }
    }
}

#[test]
fn space_plays_an_ended_song_again_and_does_nothing_without_one() {
    let mut s = AppState::new();
    assert!(reduce(&mut s, Action::TogglePlay).is_empty() && reduce(&mut s, Action::SeekBy(5)).is_empty());
    assert!(!s.playback.is_playing);

    let mut s = state_with(2, 2, 1);
    s.playback.is_playing = true;
    song_ends(&mut s);
    assert!(reduce(&mut s, Action::SeekBy(5)).is_empty(), "nothing loaded to seek in");
    assert_eq!(played(&reduce(&mut s, Action::TogglePlay)), Some("spotify:track:1"), "loaded again, not resumed");
    assert!(matches!(&reduce(&mut s, Action::TogglePlay)[..], [Effect::Pause]));
    assert!(matches!(&reduce(&mut s, Action::TogglePlay)[..], [Effect::Resume]));
}

#[test]
fn a_page_that_fails_after_the_last_loaded_song_stops_playback() {
    for (ended, stays_playing) in [(true, false), (false, true)] {
        let mut s = state_with(3, 5, 2);
        s.playback.is_playing = true;
        let asked = if ended { song_ends(&mut s) } else { reduce(&mut s, Action::Next) }.remove(0);
        reduce(&mut s, Action::PortFailed(asked, "offline".into()));
        assert_eq!(s.playback.is_playing, stays_playing, "ended: {ended}");
    }
}

#[test]
fn seeking_stops_at_both_ends_of_the_song() {
    let mut s = state_with(1, 1, 0);
    for (by, to) in [(-5, 0), (170, 170), (30, 180), (5, 180)] {
        let fx = reduce(&mut s, Action::SeekBy(by));
        assert!(matches!(fx[..], [Effect::Seek { position_ms }] if position_ms == to * 1000), "{by}: {fx:?}");
    }
}

#[test]
fn the_song_made_ready_is_the_one_that_plays_next() {
    let ready = |s: &mut AppState| match &reduce(s, Action::PreloadNext)[..] {
        [Effect::Preload { track }] => Some(track.clone()),
        [] => None,
        fx => panic!("{fx:?}"),
    };
    let mut s = state_with(5, 9, 0);
    for _ in 0..3 {
        let next = ready(&mut s);
        assert!(next.is_some());
        assert_eq!(played(&song_ends(&mut s)), next.as_deref());
    }
    reduce(&mut s, Action::ToggleShuffle);
    let next = ready(&mut s);
    assert_eq!(played(&song_ends(&mut s)), next.as_deref(), "shuffled");

    let mut s = state_with(5, 9, 4);
    assert_eq!(ready(&mut s), None, "the next page isn't read early");
}

#[test]
fn a_song_that_cant_be_made_ready_doesnt_stop_the_one_playing() {
    let mut s = state_with(3, 3, 0);
    s.playback.is_playing = true;
    assert!(reduce(&mut s, Action::PlaybackFailed(track(1).uri, "track unavailable".into())).is_empty());
    assert!(s.playback.is_playing && s.last_error.is_none());
}

#[test]
fn the_bar_moves_with_the_sound_not_with_the_key() {
    let mut s = state_with(3, 3, 0);
    s.playback.is_playing = true;
    reduce(&mut s, Action::Next);
    s.last_sync -= Duration::from_secs(4);
    assert_eq!(s.display_progress(), Duration::ZERO, "still loading");

    reduce(&mut s, Action::PlayerAt(track(0).uri, Duration::from_secs(90)));
    assert_eq!(s.display_progress(), Duration::ZERO, "the song before this one");
    reduce(&mut s, Action::PlayerAt(track(1).uri, Duration::from_secs(1)));
    s.last_sync -= Duration::from_secs(4);
    assert_eq!(s.display_progress().as_secs(), 5);
}

#[test]
fn r_reconnects_only_when_it_can_help_and_every_30_seconds() {
    let presses = |s: &mut AppState| (0..20).map(|_| reduce(s, Action::Reconnect).len()).sum::<usize>();
    let wait = |s: &mut AppState| s.reconnected_at = s.reconnected_at.map(|at| at - AppState::RECONNECT_EVERY);
    let failing = |s: &mut AppState| (0..3).for_each(|_| drop(fail_current(s)));
    let offline = || Action::Connection(Connection::Offline("no network".into()));
    let mut s = state_with(9, 9, 0);
    assert_eq!(presses(&mut s), 0, "all is well");
    reduce(&mut s, Action::Connection(Connection::Reconnecting));
    assert_eq!(presses(&mut s), 0, "already reconnecting");

    reduce(&mut s, offline());
    assert_eq!(presses(&mut s), 1, "the first goes at once");
    for state in [offline(), Action::Connection(Connection::LoggingIn)] {
        reduce(&mut s, state);
        assert_eq!(presses(&mut s), 0, "too soon after the last one");
        wait(&mut s);
        assert_eq!(presses(&mut s), 1, "30 s later");
    }

    reduce(&mut s, Action::Connection(Connection::Online));
    wait(&mut s);
    assert_eq!(presses(&mut s), 0, "back online");
    failing(&mut s);
    assert_eq!(presses(&mut s), 1, "online, but nothing plays");
    reduce(&mut s, Action::Connection(Connection::Online));
    failing(&mut s);
    assert_eq!(presses(&mut s), 0, "too soon here too");
    wait(&mut s);
    reduce(&mut s, Action::Next);
    let playing = s.playback.track.as_ref().unwrap().uri.clone();
    reduce(&mut s, Action::PlayerAt(playing, Duration::ZERO));
    assert_eq!(presses(&mut s), 0, "songs play again");
}

#[test]
fn r_logs_in_again_after_a_refused_login_and_leaves_a_live_stream_alone() {
    let wait = |s: &mut AppState| s.reconnected_at = s.reconnected_at.map(|at| at - AppState::RECONNECT_EVERY);
    let r = |s: &mut AppState| reduce(s, Action::Reconnect);
    let mut s = state_with(3, 3, 0);
    reduce(&mut s, Action::ClientRefused);
    assert!(r(&mut s).is_empty(), "a browser login with a refused id never comes back");
    let mut s = state_with(3, 3, 0);
    reduce(&mut s, Action::LoginExpired);
    assert!(matches!(r(&mut s)[..], [Effect::Login]));
    assert_eq!(s.connection, Connection::Online);
    assert!(r(&mut s).is_empty(), "too soon");
    reduce(&mut s, Action::PortFailed(Effect::Login, "no answer".into()));
    wait(&mut s);
    assert!(matches!(r(&mut s)[..], [Effect::Login]), "a failed login can be tried again");
    reduce(&mut s, Action::LoggedIn);
    wait(&mut s);
    assert!(r(&mut s).is_empty(), "nothing to fix");
}

#[test]
fn a_reconnect_that_ends_late_cant_hide_that_the_player_is_gone() {
    let mut s = state_with(3, 3, 0);
    s.playback.is_playing = true;
    reduce(&mut s, Action::Connection(Connection::NoSound));
    for late in [Connection::Online, Connection::Reconnecting, Connection::Offline("no network".into())] {
        assert!(reduce(&mut s, Action::Connection(late)).is_empty());
        assert_eq!(s.connection, Connection::NoSound);
    }
}

#[test]
fn songs_known_to_be_unavailable_are_passed_over_both_ways() {
    let mut s = state_with(8, 8, 0);
    (1..6).for_each(|i| s.play_queue.items[i].playable = false);
    assert_eq!(played(&song_ends(&mut s)), Some("spotify:track:6"));
    assert_eq!(played(&reduce(&mut s, Action::Previous)), Some("spotify:track:0"));
    assert_eq!(s.queue.first().map(|t| t.title.as_str()), Some("t6"), "what's next");
    assert!(s.last_error.is_none());
}

#[test]
fn songs_found_to_be_unavailable_are_tried_once_and_never_stop_playback() {
    let turns_out = |s: &mut AppState| {
        let uri = s.playback.track.clone().unwrap().uri;
        reduce(s, Action::Unavailable(uri))
    };
    let mut s = state_with(6, 6, 0);
    s.playback.is_playing = true;
    for next in 1..6 {
        assert_eq!(played(&turns_out(&mut s)), Some(track(next).uri.as_str()));
    }
    assert!(s.playback.is_playing && !s.stream_failing);

    // Nothing left that can play: it ends, even on repeat-all.
    s.playback.repeat = RepeatMode::Context;
    assert!(turns_out(&mut s).is_empty());
    assert!(!s.playback.is_playing);

    let mut s = state_with(2, 2, 0);
    s.playback.repeat = RepeatMode::Track;
    assert_eq!(played(&turns_out(&mut s)), Some("spotify:track:1"), "not the same one over and over");

    // The next song, found out while this one plays.
    let mut s = state_with(3, 3, 0);
    assert!(reduce(&mut s, Action::Unavailable(track(1).uri)).is_empty());
    assert_eq!(played(&song_ends(&mut s)), Some("spotify:track:2"));
}

#[test]
fn failures_with_songs_played_between_dont_stop_playback() {
    let mut s = state_with(8, 8, 0);
    for _ in 0..3 {
        assert!(played(&fail_current(&mut s)).is_some(), "on to the next");
        let playing = s.playback.track.clone().unwrap().uri;
        reduce(&mut s, Action::PlayerAt(playing, Duration::ZERO));
        reduce(&mut s, Action::Next);
    }
}

#[test]
fn previous_calls_off_a_next_waiting_for_its_page() {
    let mut s = state_with(3, 10, 2);
    assert_eq!(fetched_tracks_at(&reduce(&mut s, Action::Next)), Some(3));
    reduce(&mut s, Action::Previous);
    let next = page_at((3..6).map(track).collect(), 10, 3);
    assert_eq!(played(&reduce(&mut s, Action::LoadedTracks(CTX.into(), next))), None);
}

#[test]
fn next_past_the_loaded_songs_moves_on_under_repeat_one() {
    let mut s = state_with(3, 10, 2);
    s.playback.repeat = RepeatMode::Track;
    reduce(&mut s, Action::Next);
    let next = page_at((3..6).map(track).collect(), 10, 3);
    assert_eq!(played(&reduce(&mut s, Action::LoadedTracks(CTX.into(), next))), Some("spotify:track:3"));
}

#[test]
fn a_song_ending_as_n_is_pressed_doesnt_skip_the_next_one() {
    let mut s = state_with(3, 3, 0);
    s.playback.is_playing = true;
    assert_eq!(played(&reduce(&mut s, Action::Next)), Some("spotify:track:1"));
    assert_eq!(played(&reduce(&mut s, Action::TrackEnded(track(0).uri))), None, "that was the song before");
}
