//! `:remove album:<name>` and the like: something the user added, found by its
//! full name wherever they are, whatever the cursor is on.

use super::action::Edit;
use super::filter::{plain, Named};
use super::model::{Album, Artist, Playlist, Track, LIKED_URI};

/// What `:remove` was asked for by name.
#[derive(Debug, PartialEq, Eq)]
pub enum Request<'a> {
    Album(&'a str),
    Artist(&'a str),
    /// `list`: the playlist after `in:`; Liked Songs without one.
    Song {
        name: &'a str,
        list: Option<&'a str>,
    },
}

/// `None`: not the `kind:name` form. `Err`: it is, misused (its usage).
pub fn parse(words: &str) -> Option<Result<Request<'_>, &'static str>> {
    let (kind, rest) = words.split_once(':')?;
    let name = rest.trim();
    let or_usage = |request, usage| if name.is_empty() { Err(usage) } else { Ok(request) };
    Some(match kind.trim().to_lowercase().as_str() {
        "album" => or_usage(Request::Album(name), "Usage: :remove album:<name>"),
        "artist" => or_usage(Request::Artist(name), "Usage: :remove artist:<name>"),
        "song" => parse_song(rest),
        _ => return None,
    })
}

fn parse_song(rest: &str) -> Result<Request<'_>, &'static str> {
    const IN: &str = " in:";
    // The last one, so a title may hold it too.
    let (name, list) = match rest.to_ascii_lowercase().rfind(IN) {
        Some(at) => (rest[..at].trim(), Some(rest[at + IN.len()..].trim())),
        None => (rest.trim(), None),
    };
    if name.is_empty() || list == Some("") {
        return Err("Usage: :remove song:<name>, or song:<name> in:<playlist>");
    }
    Ok(Request::Song { name, list })
}

/// A list of added things to look through.
#[derive(Clone, Debug)]
pub enum Added {
    Albums,
    Artists,
    /// Liked Songs, or a playlist the user owns.
    Songs(Playlist),
}

/// Such a list, read whole.
#[derive(Debug)]
pub enum Listed {
    Albums(Vec<Album>),
    Artists(Vec<Artist>),
    Songs(Vec<Track>),
}

#[derive(Clone, Debug)]
pub struct Lookup {
    pub among: Added,
    /// As typed; it matches a full name, any case and spacing.
    pub name: String,
}

impl Lookup {
    pub fn found_in(&self, listed: &Listed) -> Vec<Edit> {
        match (listed, &self.among) {
            (Listed::Albums(all), _) => self.albums(all),
            (Listed::Artists(all), _) => self.artists(all),
            (Listed::Songs(all), Added::Songs(list)) => self.songs(all, list),
            (Listed::Songs(_), _) => vec![],
        }
    }

    pub fn albums(&self, all: &[Album]) -> Vec<Edit> {
        self.matches(all, Edit::Unsave)
    }

    pub fn artists(&self, all: &[Artist]) -> Vec<Edit> {
        self.matches(all, Edit::Unfollow)
    }

    pub fn songs(&self, all: &[Track], list: &Playlist) -> Vec<Edit> {
        self.matches(all, |track| {
            if list.uri == LIKED_URI {
                Edit::Unlike(track)
            } else {
                Edit::TakeOut { playlist: list.clone(), track }
            }
        })
    }

    /// The removal of each match; copies of one song count once.
    fn matches<T: Named + Clone>(&self, all: &[T], remove: impl Fn(T) -> Edit) -> Vec<Edit> {
        let wanted = plain(&self.name);
        let mut found: Vec<Edit> = Vec::new();
        for edit in all.iter().filter(|i| plain(i.name()) == wanted).cloned().map(remove) {
            if !found.iter().any(|f| f.uri() == edit.uri()) {
                found.push(edit);
            }
        }
        found
    }

    pub fn place(&self) -> &str {
        match &self.among {
            Added::Albums => "your albums",
            Added::Artists => "the artists you follow",
            Added::Songs(list) => &list.name,
        }
    }

    pub fn not_found(&self) -> String {
        format!("“{}” isn't in {}, so there's nothing to remove.", self.name, self.place())
    }

    /// More than one has the name: none goes until the user points at it.
    pub fn several(&self, found: &[Edit]) -> String {
        let by: Vec<String> = found
            .iter()
            .filter_map(|edit| match edit {
                Edit::Unsave(a) => Some(a.artist.clone()),
                Edit::Unlike(t) | Edit::TakeOut { track: t, .. } => Some(t.artist_line()),
                _ => None,
            })
            .filter(|by| !by.is_empty())
            .collect();
        let by = if by.is_empty() { String::new() } else { format!(" (by {})", by.join("; ")) };
        let how = match self.among {
            Added::Songs(_) => "Open it, put the cursor on one, then :remove.",
            _ => "Put the cursor on one in the library, then :remove.",
        };
        format!("{} in {} are named “{}”{by}. {how}", found.len(), self.place(), self.name)
    }
}
