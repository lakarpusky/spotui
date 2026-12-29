//! What plays: the song and its state, the queue it came from, and the order
//! the queue is played in.

use crate::app::model::{RepeatMode, Track, Uri};
use crate::app::store::Paged;
use std::time::{Duration, Instant};

/// Tracks that may fail to load in a row before playback stops.
pub(in crate::app) const MAX_FAILED_IN_ROW: u8 = 3;

/// What the player is doing with the current song. Only a loaded one can be
/// resumed; an ended or failed one has to be loaded again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transport {
    /// Nothing loaded and not meant to play.
    #[default]
    Stopped,
    /// Nothing loaded but still meant to play: between two songs.
    Between,
    /// Asked for, no sound yet. `paused`: it stays silent once in.
    Loading {
        paused: bool,
    },
    Playing,
    Paused,
}

impl Transport {
    /// Meant to play, whether or not there's sound yet.
    pub fn is_playing(self) -> bool {
        matches!(self, Self::Between | Self::Loading { paused: false } | Self::Playing)
    }

    /// The player holds no song.
    pub fn is_empty(self) -> bool {
        matches!(self, Self::Stopped | Self::Between)
    }

    /// Play or pause, whatever is loaded.
    pub fn set_playing(&mut self, play: bool) {
        *self = match *self {
            Self::Stopped | Self::Between => {
                if play {
                    Self::Between
                } else {
                    Self::Stopped
                }
            }
            Self::Loading { .. } => Self::Loading { paused: !play },
            Self::Playing | Self::Paused => {
                if play {
                    Self::Playing
                } else {
                    Self::Paused
                }
            }
        };
    }

    /// A song is asked for.
    pub fn load(&mut self) {
        *self = Self::Loading { paused: !self.is_playing() };
    }

    /// The player has it: there's sound, or there would be.
    pub fn loaded(&mut self) {
        *self = if self.is_playing() { Self::Playing } else { Self::Paused };
    }

    /// The player holds nothing any more.
    pub fn unload(&mut self) {
        *self = if self.is_playing() { Self::Between } else { Self::Stopped };
    }
}

pub struct Player {
    pub track: Option<Track>,
    pub transport: Transport,
    /// As of `last_sync`; see `display_progress`.
    pub progress: Duration,
    pub last_sync: Instant,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// 0..=100
    pub volume: u8,
    /// What plays next: the list playback was started from, kept apart from
    /// the list on screen so browsing never changes it.
    pub context: Option<Uri>,
    /// The playing list's name, saved when playback starts, so it's right
    /// even after browsing away (search results, an album from search).
    pub name: Option<String>,
    /// `selected` is the song playing.
    pub queue: Paged<Track>,
    /// The Esc trail playback started from, restored by `g`.
    pub back: Vec<Uri>,
    /// The songs coming up, as shown.
    pub upcoming: Vec<Track>,
    /// Shuffled play order of the queue (indices). Empty when shuffle is off.
    /// Rebuilt on toggle; new pages join what's to come.
    pub shuffle_order: Vec<usize>,
    pub shuffle_cursor: usize,
    /// The queue's order when it was started from a sorted list; empty otherwise.
    pub play_order: Vec<usize>,
    /// For shuffling.
    pub rng: fastrand::Rng,
    /// Tracks that failed to load in a row. Playback stops at a limit instead
    /// of running through the whole list (e.g. while offline).
    pub failed_in_row: u8,
    /// The current song has had its second try.
    pub retried: bool,
    /// When true, the next successful LoadedTracks should immediately advance
    /// to the first newly loaded track (used when Next/EndOfTrack hits the
    /// page boundary).
    pub pending_advance: bool,
    /// Album picked to play (Ctrl+Enter), waiting for its tracks, with the
    /// Esc trail it was picked from.
    pub pending_album: Option<(Uri, Vec<Uri>)>,
    /// Play once the stream is back: it was playing when it dropped, or a
    /// track was started meanwhile.
    pub resume_on_reconnect: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            track: None,
            transport: Transport::default(),
            progress: Duration::ZERO,
            last_sync: Instant::now(),
            shuffle: false,
            repeat: RepeatMode::default(),
            volume: 100,
            context: None,
            name: None,
            queue: Paged::default(),
            back: Vec::new(),
            upcoming: Vec::new(),
            shuffle_order: Vec::new(),
            shuffle_cursor: 0,
            play_order: Vec::new(),
            rng: fastrand::Rng::new(),
            failed_in_row: 0,
            retried: false,
            pending_advance: false,
            pending_album: None,
            resume_on_reconnect: false,
        }
    }
}

impl Player {
    pub fn is_playing(&self) -> bool {
        self.transport.is_playing()
    }

    /// Progress to show = last known progress + time since the last push while
    /// there's sound, clamped to track length. Keeps the bar moving between playback
    /// events without the reducer doing clock math.
    pub fn display_progress(&self) -> Duration {
        if self.transport != Transport::Playing {
            return self.progress;
        }
        let p = self.progress + self.last_sync.elapsed();
        match &self.track {
            Some(t) => p.min(t.duration),
            None => p,
        }
    }

    /// `t` is the current song from here, asked for and meant to play.
    pub fn begin(&mut self, t: Track) {
        self.track = Some(t);
        self.retried = false;
        self.transport = Transport::Loading { paused: false };
        self.progress = Duration::ZERO;
        self.last_sync = Instant::now();
        self.upcoming = self.next_songs(10);
    }

    /// It plays once the stream is back.
    pub fn wait_for_stream(&mut self) {
        self.transport.set_playing(false);
        self.resume_on_reconnect = true;
    }

    /// The progress bar holds still until the stream is back.
    pub fn stream_dropped(&mut self) {
        self.progress = self.display_progress();
        self.last_sync = Instant::now();
        self.resume_on_reconnect = self.is_playing();
        self.transport.set_playing(false);
    }

    /// The song to load again, if there's one: the new connection has nothing.
    pub fn stream_back(&mut self) -> Option<Uri> {
        self.failed_in_row = 0;
        let play = std::mem::take(&mut self.resume_on_reconnect);
        let uri = self.track.as_ref()?.uri.clone();
        self.transport.set_playing(play);
        Some(uri)
    }

    /// The current song is asked for again.
    pub fn load_again(&mut self) {
        self.transport.load();
        self.last_sync = Instant::now();
    }

    /// Passed over from now on.
    pub fn mark_unavailable(&mut self, uri: &str) {
        let playing = self.track.iter_mut();
        playing.chain(&mut self.queue.items).filter(|t| t.uri == uri).for_each(|t| t.playable = false);
        self.upcoming = self.next_songs(10);
    }

    /// `list` (from `context`) is the play queue from here; `back` is the Esc
    /// trail `g` returns with.
    pub fn take_queue(&mut self, context: Uri, name: Option<String>, list: Paged<Track>, back: Vec<Uri>) {
        self.failed_in_row = 0;
        self.pending_album = None;
        self.back = back;
        self.name = name;
        self.context = Some(context);
        self.play_order = list.sort.map_or_else(Vec::new, |_| list.matching(""));
        self.queue = list;
        if self.shuffle {
            self.rebuild_shuffle();
        }
    }

    /// The queue moves to the song at `at`.
    pub fn go_to(&mut self, at: usize) -> Option<Track> {
        let t = self.queue.items.get(at)?.clone();
        self.queue.selected = at;
        // A page still on its way for `n` mustn't move on from here.
        self.pending_advance = false;
        Some(t)
    }

    /// The queue index of the `turn`th song, which shuffle now stands on.
    pub fn take_turn(&mut self, turn: usize) -> Option<usize> {
        let at = self.queue_index(turn)?;
        if self.shuffle {
            self.shuffle_cursor = turn;
        }
        Some(at)
    }

    /// Nothing left to play.
    pub fn list_ended(&mut self) {
        self.transport.set_playing(false);
        self.progress = Duration::ZERO;
    }

    /// The player holds the song no longer; the bar stays where it got to.
    pub fn drop_song(&mut self) {
        self.progress = self.display_progress();
        self.transport.unload();
    }

    /// Where the player says it is. False for a song it isn't holding here.
    pub fn seen_at(&mut self, uri: &str, position: Duration) -> bool {
        let held = self.track.as_ref().is_some_and(|t| t.uri == uri) && !self.transport.is_empty();
        if held {
            self.transport.loaded();
            self.failed_in_row = 0;
            self.progress = position;
            self.last_sync = Instant::now();
        }
        held
    }

    /// The current song's one second try.
    pub fn retry(&mut self) -> bool {
        if self.retried || self.track.is_none() {
            return false;
        }
        self.retried = true;
        self.progress = self.display_progress();
        true
    }

    /// Counts a song that couldn't play. False once too many in a row have:
    /// playback stops there.
    pub fn may_try_next(&mut self) -> bool {
        self.failed_in_row += 1;
        if self.failed_in_row < MAX_FAILED_IN_ROW {
            return true;
        }
        self.failed_in_row = 0;
        self.transport.set_playing(false);
        false
    }

    /// Shuffle the play queue, the current track first.
    pub fn rebuild_shuffle(&mut self) {
        let len = self.queue.items.len();
        let mut order: Vec<usize> = (0..len).collect();
        self.rng.shuffle(&mut order);
        if let Some(idx) = order.iter().position(|&i| i == self.queue.selected) {
            order.swap(0, idx);
        }
        self.shuffle_order = order;
        self.shuffle_cursor = 0;
    }

    /// Tracks from `from` on joined the queue: each goes to a random place among
    /// the songs still to come, so what played (Previous) stays as it was.
    pub fn extend_shuffle(&mut self, from: usize) {
        if self.shuffle_order.is_empty() {
            return self.rebuild_shuffle();
        }
        for i in from..self.queue.items.len() {
            let ahead = self.shuffle_order.len() - self.shuffle_cursor;
            let at = self.shuffle_cursor + 1 + self.rng.usize(..ahead);
            self.shuffle_order.insert(at, i);
        }
    }

    /// Tracks from `from` on joined a queue started sorted: they're ordered in
    /// with the songs still to come.
    pub fn extend_order(&mut self, from: usize) {
        let Some(sort) = self.queue.sort.filter(|_| !self.play_order.is_empty()) else { return };
        let ahead = self.play_order.iter().position(|&i| i == self.queue.selected).map_or(0, |at| at + 1);
        self.play_order.extend(from..self.queue.items.len());
        let items = &self.queue.items;
        self.play_order[ahead..].sort_by(|&a, &b| sort.order(&items[a], &items[b]));
    }

    /// Repeat-all starts the list over after its last song, once all of it is here.
    pub fn goes_round(&self) -> bool {
        self.repeat == RepeatMode::Context && !self.queue.has_more()
    }

    /// The queue index of the `turn`th song to play: shuffle has its own order.
    pub fn queue_index(&self, turn: usize) -> Option<usize> {
        if self.shuffle {
            return self.shuffle_order.get(turn).copied();
        }
        if !self.play_order.is_empty() {
            return self.play_order.get(turn).copied();
        }
        (turn < self.queue.items.len()).then_some(turn)
    }

    pub fn song_at(&self, turn: usize) -> Option<&Track> {
        self.queue.items.get(self.queue_index(turn)?)
    }

    /// The current song's turn. By place, not by song: a list can hold the same
    /// one twice.
    pub fn turn_now(&self) -> usize {
        if self.shuffle {
            return self.shuffle_cursor;
        }
        let at = self.queue.selected;
        self.play_order.iter().position(|&i| i == at).unwrap_or(at)
    }

    /// The turn of the nearest song that can play, going `step` (1 or -1) at a
    /// time. None at either end, or if more has to be read.
    pub fn turn_at(&self, step: i32) -> Option<usize> {
        let mut turn = self.turn_now();
        // Once round at most, back to the current one.
        for _ in 0..self.queue.items.len() {
            turn = turn.checked_add_signed(step as isize)?;
            if self.song_at(turn).is_none() {
                if step < 0 || !self.goes_round() {
                    return None;
                }
                turn = 0;
            }
            if self.song_at(turn).is_some_and(|t| t.playable) {
                return Some(turn);
            }
        }
        None
    }

    /// The songs coming up, in the order they'll play: shuffle order when
    /// shuffling, and the start of the list again on repeat-all once the whole
    /// list has played. Repeat-one isn't spelled out here (↻¹ shows it), so
    /// "Next:" names the song `n` moves to.
    pub fn next_songs(&self, n: usize) -> Vec<Track> {
        let len = self.queue.items.len();
        let songs = |turns: std::ops::Range<usize>, n| -> Vec<Track> {
            turns.filter_map(|turn| self.song_at(turn)).filter(|t| t.playable).take(n).cloned().collect()
        };
        let next = songs(self.turn_now() + 1..len, n);
        if next.is_empty() && self.goes_round() {
            return songs(0..len, 1);
        }
        next
    }
}
