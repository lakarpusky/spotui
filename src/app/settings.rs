//! The settings kept between runs, and the page (`:settings`) that changes them.

use serde::{Deserialize, Serialize};

use super::model::{RepeatMode, Uri};

/// Streaming bitrate. The player is built with it, so a change applies from
/// the next start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[default]
    #[serde(rename = "160")]
    Kbps160,
    #[serde(rename = "320")]
    Kbps320,
}

impl Quality {
    pub fn other(self) -> Self {
        match self {
            Self::Kbps160 => Self::Kbps320,
            Self::Kbps320 => Self::Kbps160,
        }
    }
}

/// How the main panel lays out what it shows (`:view:…`). A track list is a
/// list or compact (a line per song, no artist); an artist page a grid or a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    List,
    Grid,
    Compact,
}

/// The look of cover art: half-blocks, a coarse image, or the image as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverEra {
    #[default]
    Pixeled,
    Semi,
    Clear,
}

impl CoverEra {
    const ORDER: [Self; 3] = [Self::Pixeled, Self::Semi, Self::Clear];

    /// The era `dir` steps away, wrapping.
    pub fn step(self, dir: i32) -> Self {
        let i = Self::ORDER.iter().position(|era| *era == self).unwrap_or(0) as i32;
        Self::ORDER[(i + dir).rem_euclid(3) as usize]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 0..=100. Not on the page: it's simply the last one used.
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub lib_width: u16,
    pub quality: Quality,
    pub track_view: ViewMode,
    pub artist_view: ViewMode,
    pub album_column: bool,
    pub time_column: bool,
    pub cover_era: CoverEra,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 100,
            shuffle: false,
            repeat: RepeatMode::Off,
            lib_width: 26,
            quality: Quality::default(),
            track_view: ViewMode::List,
            artist_view: ViewMode::Grid,
            album_column: true,
            time_column: true,
            cover_era: CoverEra::default(),
        }
    }
}

impl Settings {
    /// The file can be edited by hand, so its numbers are brought into range.
    pub fn in_range(mut self) -> Self {
        self.volume = self.volume.min(100);
        self.lib_width = fit_width(self.lib_width.into());
        if self.track_view == ViewMode::Grid {
            self.track_view = ViewMode::List;
        }
        if self.artist_view == ViewMode::Compact {
            self.artist_view = ViewMode::Grid;
        }
        self
    }
}

/// The library pane's width, within what the screen can lay out.
pub fn fit_width(width: i32) -> u16 {
    width.clamp(14, 60) as u16
}

/// Fits `[Artists Playlists]`, the longest pair of list names, with the pane's
/// borders and padding.
const NAMES_W: u16 = 23;

/// The widest the library pane is shown in a window: a third, so the songs
/// keep the rest, but never too narrow for the list names.
pub fn library_max(window: u16) -> u16 {
    fit_width(i32::from((window / 3).max(NAMES_W)))
}

/// A window narrower than this shows one pane, the focused one.
pub const TWO_PANES: u16 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Shuffle,
    Repeat,
    Quality,
    LibraryWidth,
    TrackView,
    ArtistView,
    AlbumColumn,
    TimeColumn,
    CoverEra,
}

impl Row {
    pub const ALL: [Self; 9] = [
        Self::Shuffle,
        Self::Repeat,
        Self::Quality,
        Self::LibraryWidth,
        Self::TrackView,
        Self::ArtistView,
        Self::AlbumColumn,
        Self::TimeColumn,
        Self::CoverEra,
    ];
}

pub struct SettingsPage {
    /// Index into `Row::ALL`.
    pub selected: usize,
    /// The artist page it was opened over, for Esc. A track list needs no
    /// note: it stays loaded behind the page.
    pub artist: Option<Uri>,
}
