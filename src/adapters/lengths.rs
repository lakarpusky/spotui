//! The length of every Liked Song, kept so only what changed is read again:
//! Spotify gives no total, and sends 50 songs a call.

use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
pub struct LikedLengths {
    /// Each row, newest first: its uri (empty with no song) and milliseconds.
    songs: Vec<(String, u64)>,
}

impl From<Vec<(String, u64)>> for LikedLengths {
    fn from(songs: Vec<(String, u64)>) -> Self {
        Self { songs }
    }
}

impl LikedLengths {
    pub fn count(&self) -> u32 {
        self.songs.len() as u32
    }

    pub fn total(&self) -> Duration {
        Duration::from_millis(self.songs.iter().map(|(_, ms)| ms).sum())
    }

    /// The count and newest song, as Liked Songs' own tag puts them.
    pub fn tag(&self) -> String {
        format!("{} {}", self.songs.len(), self.songs.first().map_or("", |(uri, _)| uri))
    }

    /// `read`, the rows from the top, completed with the ones here it hasn't
    /// reached: they're the same once as many are left after its last song as
    /// there were, since new songs only go on top.
    pub fn completed(&self, read: &[(String, u64)], count: usize) -> Option<Self> {
        let last = read.iter().rposition(|(uri, _)| !uri.is_empty())?;
        let at = self.songs.iter().position(|(uri, _)| *uri == read[last].0)? + 1;
        let same = count.checked_sub(last + 1) == Some(self.songs.len() - at);
        same.then(|| read[..=last].iter().chain(&self.songs[at..]).cloned().collect::<Vec<_>>().into())
    }

    pub fn liked(&mut self, uri: &str, ms: u64) {
        self.unliked(uri);
        self.songs.insert(0, (uri.to_string(), ms));
    }

    pub fn unliked(&mut self, uri: &str) {
        self.songs.retain(|(u, _)| u != uri);
    }
}
