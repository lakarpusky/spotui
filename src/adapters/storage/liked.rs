//! Every Liked Song, kept as one list: a like or an unlike shifts every page, so
//! the stored pages alone would lose all but the first.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::app::model::Track;

#[derive(Default, Serialize, Deserialize)]
pub struct LikedSongs {
    /// Each row, newest first; `None` when the song is unavailable.
    songs: Vec<Option<Track>>,
}

impl From<Vec<Option<Track>>> for LikedSongs {
    fn from(songs: Vec<Option<Track>>) -> Self {
        Self { songs }
    }
}

fn uri(row: &Option<Track>) -> &str {
    row.as_ref().map_or("", |t| &t.uri)
}

impl LikedSongs {
    pub fn count(&self) -> u32 {
        self.songs.len() as u32
    }

    pub fn total(&self) -> Duration {
        self.songs.iter().flatten().map(|t| t.duration).sum()
    }

    /// The count and newest song, as Liked Songs' own tag puts them.
    pub fn tag(&self) -> String {
        format!("{} {}", self.songs.len(), self.songs.first().map_or("", uri))
    }

    pub fn into_rows(self) -> Vec<Option<Track>> {
        self.songs
    }

    /// `read`, the rows from the top, completed with the ones here it hasn't
    /// reached: they're the same once as many are left after its last song as
    /// there were, since new songs only go on top.
    pub fn completed(&self, read: &[Option<Track>], count: usize) -> Option<Self> {
        let last = read.iter().rposition(|row| !uri(row).is_empty())?;
        let at = self.songs.iter().position(|row| uri(row) == uri(&read[last]))? + 1;
        let same = count.checked_sub(last + 1) == Some(self.songs.len() - at);
        same.then(|| read[..=last].iter().chain(&self.songs[at..]).cloned().collect::<Vec<_>>().into())
    }

    pub fn liked(&mut self, track: Track) {
        self.unliked(&track.uri);
        self.songs.insert(0, Some(track));
    }

    pub fn unliked(&mut self, gone: &str) {
        self.songs.retain(|row| uri(row) != gone);
    }
}
