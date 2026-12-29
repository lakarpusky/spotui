//! The order the queue is played in: its own, the sorted list's, or shuffled.

use crate::app::model::{RepeatMode, Track};
use crate::app::player::Player;

impl Player {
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
