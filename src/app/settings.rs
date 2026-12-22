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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 0..=100. Not on the page: it's simply the last one used.
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub lib_width: u16,
    pub quality: Quality,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 100,
            shuffle: false,
            repeat: RepeatMode::Off,
            lib_width: 26,
            quality: Quality::default(),
        }
    }
}

impl Settings {
    /// The file can be edited by hand, so its numbers are brought into range.
    pub fn in_range(mut self) -> Self {
        self.volume = self.volume.min(100);
        self.lib_width = fit_width(self.lib_width.into());
        self
    }
}

/// The library pane's width, within what the screen can lay out.
pub fn fit_width(width: i32) -> u16 {
    width.clamp(14, 60) as u16
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Shuffle,
    Repeat,
    LibraryWidth,
    Quality,
}

impl Row {
    pub const ALL: [Self; 4] = [Self::Shuffle, Self::Repeat, Self::LibraryWidth, Self::Quality];
}

pub struct SettingsPage {
    /// Index into `Row::ALL`.
    pub selected: usize,
    /// The artist page it was opened over, for Esc. A track list needs no
    /// note: it stays loaded behind the page.
    pub artist: Option<Uri>,
}
