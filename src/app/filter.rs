//! Filters: by name (`:/text`, the focused panel) and by release type
//! (`:albums` …, the artist page), alone or together (`:albums /live`). What a
//! filter keeps, and how its commands read and apply, all live here. So does
//! the order a track list or artist page is shown in (`:sort`), since both decide
//! what's on screen.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use super::action::Effect;
use super::model::{Album, Artist, Playlist, Release, ReleaseKind, Track};
use super::reducer::{load_releases, read_to_sort, set_error};
use super::state::{AppState, ArtistPage, LibraryMode, Pane, View};
use super::store::{step, Paged, Rows};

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
    /// What follows `sort:`: `title:asc`, `title:desc`, or `title` alone, which
    /// turns `now` around when that's by title already.
    pub fn parse(words: &str, now: Option<Self>) -> Option<Self> {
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
            Some("asc") => false,
            Some("desc") => true,
            Some(_) => return None,
            None => now.is_some_and(|s| s.by == by && !s.desc),
        };
        Some(Self { by, desc })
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
fn text_order(a: &str, b: &str) -> Ordering {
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

impl<'a, T: Named> Rows<'a, T> {
    /// Indexes of the items whose name holds `filter`, any case (all when
    /// empty), in the order shown.
    pub fn matching(&self, filter: &str) -> Vec<usize> {
        let items = &self.list.items;
        let mut hits: Vec<usize> = (0..items.len()).filter(|&i| shows(&items[i], filter)).collect();
        if let Some(sort) = self.sorted() {
            hits.sort_by(|&a, &b| sort.order(&items[a], &items[b]));
        }
        hits
    }

    /// The order in force: a list is sorted only once all of it is here.
    pub fn sorted(&self) -> Option<Sort> {
        self.sort.filter(|_| !self.list.has_more())
    }

    /// The item under the cursor, if the filter shows it.
    pub fn picked(&self, filter: &str) -> Option<&'a T> {
        self.list.items.get(self.selected).filter(|it| shows(*it, filter))
    }

    /// Where the cursor goes, moved by `delta` among what shows.
    pub fn moved(&self, filter: &str, delta: i32) -> usize {
        let wrap = !self.list.has_more();
        if filter.is_empty() && self.sorted().is_none() {
            return step(self.selected, self.list.items.len(), delta, wrap);
        }
        let hits = self.matching(filter);
        match hits.iter().position(|&i| i == self.selected) {
            Some(at) => hits[step(at, hits.len(), delta, wrap)],
            None => hits.first().copied().unwrap_or(self.selected),
        }
    }

    /// Filtered, more is read only from the last match, or with none yet.
    pub fn wants_more_matching(&self, filter: &str, margin: usize) -> bool {
        let at_end = if filter.is_empty() {
            self.selected + margin >= self.list.items.len()
        } else {
            self.matching(filter).last().is_none_or(|&i| self.selected >= i)
        };
        self.list.has_more() && !self.list.loading && at_end
    }
}

impl<T: Named> Paged<T> {
    pub fn matching(&self, filter: &str) -> Vec<usize> {
        self.rows().matching(filter)
    }

    pub fn sorted(&self) -> Option<Sort> {
        self.rows().sorted()
    }

    pub fn picked(&self, filter: &str) -> Option<&T> {
        self.rows().picked(filter)
    }

    pub fn move_matching(&mut self, filter: &str, delta: i32) {
        self.selected = self.rows().moved(filter, delta);
    }

    pub fn wants_more_matching(&self, filter: &str, margin: usize) -> bool {
        self.rows().wants_more_matching(filter, margin)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command<'a> {
    /// `:/text`; `:/` clears.
    Name(&'a str),
    /// `:albums`, or `:albums /text` to set the name too.
    Release(ReleaseFilter, Option<&'a str>),
}

/// `None`: not a filter command. `Err`: one, misused (its usage).
pub fn parse(line: &str) -> Option<Result<Command<'_>, String>> {
    if let Some(name) = line.strip_prefix('/') {
        return Some(Ok(Command::Name(name.trim())));
    }
    let (head, name) = match line.split_once('/') {
        Some((head, name)) => (head, Some(name.trim())),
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

/// Apply a parsed command. The name part costs nothing; the type part reads
/// only what isn't here yet.
pub fn apply(state: &mut AppState, cmd: Command) -> Vec<Effect> {
    match cmd {
        Command::Name(name) => set_name(state, name),
        Command::Release(filter, name) => {
            // Off the artist page `set_release` refuses, so the name stays as is.
            if let (Some(name), View::Artist(page)) = (name, &mut state.view) {
                page.name_filter = name.to_string();
                page.selected = 0;
            }
            set_release(state, filter)
        }
    }
}

/// An artist opened anew shows everything.
pub fn reset(page: &mut ArtistPage) {
    if page.filter != ReleaseFilter::All || !page.name_filter.is_empty() || page.sort.is_some() {
        page.filter = ReleaseFilter::All;
        page.name_filter.clear();
        page.sort = None;
        page.selected = 0;
    }
}

/// Only on the artist page itself, not on a release opened from it.
fn set_release(state: &mut AppState, filter: ReleaseFilter) -> Vec<Effect> {
    let View::Artist(page) = &mut state.view else {
        set_error(state, "Filters work on an artist page.".into());
        return vec![];
    };
    if page.filter == filter {
        return vec![];
    }
    page.filter = filter;
    page.selected = 0;
    let mut fx = load_releases(state);
    fx.extend(read_to_sort(state));
    fx
}

/// The focused panel's list by name. No call: more is read only when ↓ asks
/// at the last match.
fn set_name(state: &mut AppState, name: &str) -> Vec<Effect> {
    match state.focus {
        Pane::Library => {
            state.lib_filters[state.lib_mode.index()] = name.to_string();
            match state.lib_mode {
                LibraryMode::Playlists => state.playlists.move_matching(name, 0),
                LibraryMode::Artists => state.artists.move_matching(name, 0),
                LibraryMode::Albums => state.albums.move_matching(name, 0),
            }
        }
        Pane::Tracks => match &mut state.view {
            View::Artist(page) => {
                page.name_filter = name.to_string();
                page.selected = 0;
            }
            View::Tracks => {
                state.tracks_filter = name.to_string();
                let to = state.rows().moved(name, 0);
                state.select_song(to);
            }
            View::Settings(_) => set_error(state, "There's nothing to filter on this page.".into()),
        },
    }
    vec![]
}
