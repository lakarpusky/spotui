//! What plays: the song and its state, the queue it came from, and the order
//! the queue is played in.

use crate::app::model::{RepeatMode, Track, Uri};
use crate::app::store::Paged;
use std::time::{Duration, Instant};

mod queue;
pub mod transport;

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
}
