//! Filters: by name (`:/text`, the focused panel) and by release type
//! (`:albums` …, the artist page), alone or together (`:albums /live`). What a
//! filter keeps and how its commands read live here (`commands` applies them).
//! So does the order a track list or artist page is shown in (`:sort`), since both decide
//! what's on screen.

use crate::app::model::{Album, Artist, Playlist, Release, ReleaseKind, Track};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// What an artist page shows (`:albums` … `:all`). Singles and EPs share
/// Spotify's singles group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseFilter {
    #[default]
    All,
    Albums,
    Singles,
    Eps,
    Compilations,
}

impl ReleaseFilter {
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "all" => Self::All,
            "album" | "albums" => Self::Albums,
            "single" | "singles" => Self::Singles,
            "ep" | "eps" => Self::Eps,
            "comp" | "compilation" | "compilations" => Self::Compilations,
            _ => return None,
        })
    }

    /// The `include_groups` it reads; `None` is all of them.
    pub fn group(self) -> Option<ReleaseKind> {
        match self {
            Self::All => None,
            Self::Albums => Some(ReleaseKind::Album),
            Self::Singles | Self::Eps => Some(ReleaseKind::Single),
            Self::Compilations => Some(ReleaseKind::Compilation),
        }
    }

    pub fn keeps(self, r: &Release) -> bool {
        let kind = self.group().is_none_or(|k| r.kind == k);
        !r.is_unreadable()
            && kind
            && match self {
                Self::Singles => !r.is_ep(),
                Self::Eps => r.is_ep(),
                _ => true,
            }
    }
}

/// `:sort`: the order a track list is shown and played in, or an artist page's
/// cards are. Items keep Spotify's order underneath, so paging and edits work as ever.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sort {
    pub by: SortBy,
    pub desc: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortBy {
    Title,
    Album,
    Artist,
    /// Songs only.
    Time,
    /// Releases only; `Album`, `Artist` and `Time` are for songs.
    Year,
}

impl Sort {
    /// What follows `sort:`: `title:asc`, `title:desc`, or `title` alone.
    pub fn words(words: &str) -> Option<(SortBy, Option<bool>)> {
        let (by, way) = match words.split_once(':') {
            Some((by, way)) => (by, Some(way)),
            None => (words, None),
        };
        let by = match by {
            "title" => SortBy::Title,
            "album" => SortBy::Album,
            "artist" => SortBy::Artist,
            "time" => SortBy::Time,
            "year" => SortBy::Year,
            _ => return None,
        };
        let desc = match way {
            Some("asc") => Some(false),
            Some("desc") => Some(true),
            Some(_) => return None,
            None => None,
        };
        Some((by, desc))
    }

    /// With no direction given, the same column as `now` turns it around.
    pub fn toward(by: SortBy, desc: Option<bool>, now: Option<Self>) -> Self {
        let desc = desc.unwrap_or_else(|| now.is_some_and(|s| s.by == by && !s.desc));
        Self { by, desc }
    }

    /// `a` against `b`. Sort with a stable sort: equals keep Spotify's order,
    /// either way.
    pub fn order<T: Named>(self, a: &T, b: &T) -> Ordering {
        let order = a.compare(b, self.by);
        if self.desc {
            order.reverse()
        } else {
            order
        }
    }
}

/// Any case, without a copy of each text: sorting runs on every draw.
pub(in crate::app) fn text_order(a: &str, b: &str) -> Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

pub trait Named {
    fn name(&self) -> &str;

    /// Which of two comes first under `:sort`; library lists aren't sorted.
    fn compare(&self, _other: &Self, _by: SortBy) -> Ordering {
        Ordering::Equal
    }
}

impl Named for Playlist {
    fn name(&self) -> &str {
        &self.name
    }
}

impl Named for Artist {
    fn name(&self) -> &str {
        &self.name
    }
}

impl Named for Album {
    fn name(&self) -> &str {
        &self.name
    }
}

impl Named for Track {
    fn name(&self) -> &str {
        &self.title
    }

    fn compare(&self, other: &Self, by: SortBy) -> Ordering {
        match by {
            SortBy::Title => text_order(&self.title, &other.title),
            SortBy::Album => text_order(&self.album, &other.album),
            SortBy::Artist => text_order(&self.artist_line(), &other.artist_line()),
            SortBy::Time => self.duration.cmp(&other.duration),
            SortBy::Year => Ordering::Equal,
        }
    }
}

impl Named for Release {
    fn name(&self) -> &str {
        &self.name
    }

    fn compare(&self, other: &Self, by: SortBy) -> Ordering {
        match by {
            SortBy::Title => text_order(&self.name, &other.name),
            SortBy::Year => self.year.cmp(&other.year),
            SortBy::Album | SortBy::Artist | SortBy::Time => Ordering::Equal,
        }
    }
}

/// A name as commands compare it: any case, any spacing.
pub fn plain(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

pub fn shows(item: &impl Named, filter: &str) -> bool {
    filter.is_empty() || item.name().to_lowercase().contains(&filter.to_lowercase())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `:/text`; `:/` clears.
    Name(String),
    /// `:albums`, or `:albums /text` to set the name too.
    Release(ReleaseFilter, Option<String>),
}

/// `None`: not a filter command. `Err`: one, misused (its usage).
pub fn parse(line: &str) -> Option<Result<Command, String>> {
    if let Some(name) = line.strip_prefix('/') {
        return Some(Ok(Command::Name(name.trim().to_string())));
    }
    let (head, name) = match line.split_once('/') {
        Some((head, name)) => (head, Some(name.trim().to_string())),
        None => (line, None),
    };
    let mut words = head.split_whitespace();
    let word = words.next()?;
    let filter = ReleaseFilter::parse(&word.to_lowercase())?;
    if words.next().is_some() {
        return Some(Err(format!("Usage: :{word} or :{word} /name")));
    }
    Some(Ok(Command::Release(filter, name)))
}
