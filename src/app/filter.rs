//! Filters: by name (`:/text`, the focused panel) and by release type
//! (`:albums` …, the artist page), alone or together (`:albums /live`). What a
//! filter keeps, and how its commands read and apply, all live here.

use super::action::Effect;
use super::model::{Album, Artist, Playlist, Release, ReleaseKind, Track};
use super::reducer::{load_releases, release_covers, set_error};
use super::state::{step, AppState, ArtistPage, LibraryMode, Paged, Pane, View};

/// What an artist page shows (`:albums` … `:all`). Singles and EPs share
/// Spotify's singles group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// What a name filter (`:/text`) matches on.
pub trait Named {
    fn name(&self) -> &str;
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
}

impl Named for Release {
    fn name(&self) -> &str {
        &self.name
    }
}

/// A name as commands compare it: any case, any spacing.
pub fn plain(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The filter keeps `item`: its name holds `filter`, any case.
pub fn shows(item: &impl Named, filter: &str) -> bool {
    filter.is_empty() || item.name().to_lowercase().contains(&filter.to_lowercase())
}

impl<T: Named> Paged<T> {
    /// Indexes of the items whose name holds `filter`, any case; all when empty.
    pub fn matching(&self, filter: &str) -> Vec<usize> {
        (0..self.items.len()).filter(|&i| shows(&self.items[i], filter)).collect()
    }

    /// The item under the cursor, if the filter shows it.
    pub fn picked(&self, filter: &str) -> Option<&T> {
        self.items.get(self.selected).filter(|it| shows(*it, filter))
    }

    /// Move over the matches only.
    pub fn move_matching(&mut self, filter: &str, delta: i32) {
        if filter.is_empty() {
            return self.move_by(delta);
        }
        let hits = self.matching(filter);
        match hits.iter().position(|&i| i == self.selected) {
            Some(at) => self.selected = hits[step(at, hits.len(), delta, !self.has_more())],
            None => self.selected = hits.first().copied().unwrap_or(self.selected),
        }
    }

    /// Filtered, more is read only from the last match, or with none yet.
    pub fn wants_more_matching(&self, filter: &str, margin: usize) -> bool {
        if filter.is_empty() {
            return self.wants_more(margin);
        }
        let last = self.matching(filter).last().copied();
        self.has_more() && !self.loading && last.is_none_or(|i| self.selected >= i)
    }
}

/// A filter command from the `:` line.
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
    if page.filter != ReleaseFilter::All || !page.name_filter.is_empty() {
        page.filter = ReleaseFilter::All;
        page.name_filter.clear();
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
    let mut fx = release_covers(state);
    fx.extend(load_releases(state));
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
                state.tracks.move_matching(name, 0);
            }
            View::Settings(_) => set_error(state, "There's nothing to filter on this page.".into()),
        },
    }
    vec![]
}
