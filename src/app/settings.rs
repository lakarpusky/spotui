//! The settings kept between runs, and the page (`:settings`) that changes them.

use serde::{Deserialize, Serialize};

use super::model::RepeatMode;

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

/// The palette drawn with, background included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

/// How things look, as the user set it. What plays (volume, shuffle, repeat) is
/// the player's.
#[derive(Clone, Copy, Debug)]
pub struct Prefs {
    pub lib_width: u16,
    pub track_view: ViewMode,
    pub artist_view: ViewMode,
    pub album_column: bool,
    pub time_column: bool,
    pub cover_era: CoverEra,
    pub theme: Theme,
}

impl Default for Prefs {
    fn default() -> Self {
        let Settings { lib_width, track_view, artist_view, album_column, time_column, cover_era, theme, .. } =
            Settings::default();
        Self { lib_width, track_view, artist_view, album_column, time_column, cover_era, theme }
    }
}

/// What's kept in the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 0..=100. Not on the page: it's simply the last one used.
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub lib_width: u16,
    pub track_view: ViewMode,
    pub artist_view: ViewMode,
    pub album_column: bool,
    pub time_column: bool,
    pub cover_era: CoverEra,
    pub theme: Theme,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 100,
            shuffle: false,
            repeat: RepeatMode::Off,
            lib_width: 26,
            track_view: ViewMode::List,
            artist_view: ViewMode::Grid,
            album_column: true,
            time_column: true,
            cover_era: CoverEra::default(),
            theme: Theme::default(),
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
    LibraryWidth,
    TrackView,
    ArtistView,
    Theme,
    AlbumColumn,
    TimeColumn,
    CoverEra,
}

impl Row {
    pub const ALL: [Self; 9] = [
        Self::Shuffle,
        Self::Repeat,
        Self::LibraryWidth,
        Self::TrackView,
        Self::ArtistView,
        Self::Theme,
        Self::AlbumColumn,
        Self::TimeColumn,
        Self::CoverEra,
    ];
}
