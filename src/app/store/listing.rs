//! A list read a page at a time, and where a view is in it.

use std::ops::{Deref, DerefMut};
use std::time::Duration;

use crate::app::model::Track;
use crate::app::nav::filter::Sort;
use crate::app::ports::Page;

/// What Spotify's pages of one list have brought.
#[derive(Debug)]
pub struct Listing<T> {
    pub items: Vec<T>,
    /// Without the `skipped` rows.
    pub total: u32,
    /// Rows Spotify counts so far that aren't in `items` (`Page::skipped`), less
    /// those only here: the play queue keeps a song removed since.
    pub skipped: i32,
    pub loading: bool,
    /// Its first page couldn't be read: empty, but not known to be.
    pub failed: bool,
    /// The offset of a page on its way when the list was edited: it may be from
    /// before or after, so it's read again.
    pub outdated: Option<u32>,
}

impl<T> Listing<T> {
    pub const fn empty() -> Self {
        Self { items: Vec::new(), total: 0, skipped: 0, loading: false, failed: false, outdated: None }
    }

    /// Asked for, nothing here yet.
    pub const fn awaited() -> Self {
        let mut list = Self::empty();
        list.loading = true;
        list
    }

    pub fn of(items: Vec<T>, total: u32) -> Self {
        Self { items, total, ..Self::empty() }
    }

    pub fn absorb(&mut self, page: Page<T>) {
        self.items.extend(page.items);
        self.skipped += page.skipped as i32;
        self.total = page.total.saturating_add_signed(-self.skipped);
        self.loading = false;
        self.failed = false;
        self.outdated = None;
    }

    /// Call it before the edit moves where the next page starts.
    pub fn about_to_change(&mut self) {
        if self.loading {
            self.outdated.get_or_insert(self.next_offset());
        }
    }

    pub fn load_failed(&mut self) {
        self.loading = false;
        self.failed = self.items.is_empty();
        self.outdated = None;
    }

    /// Where the next page starts, as Spotify counts.
    pub fn next_offset(&self) -> u32 {
        (self.items.len() as u32).saturating_add_signed(self.skipped)
    }

    pub fn has_more(&self) -> bool {
        (self.items.len() as u32) < self.total
    }
}

impl<T: Clone> Listing<T> {
    /// The same items as a list of their own, with no page on its way.
    pub fn copy(&self) -> Self {
        Self { skipped: self.skipped, ..Self::of(self.items.clone(), self.total) }
    }
}

impl Listing<Track> {
    /// Of the songs loaded.
    pub fn length(&self) -> Duration {
        self.items.iter().map(|t| t.duration).sum()
    }
}

impl<T> Default for Listing<T> {
    fn default() -> Self {
        Self::empty()
    }
}

/// Where a view is in a list, and the order it shows it in (`:sort`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Cursor {
    pub selected: usize,
    pub sort: Option<Sort>,
}

/// A list with a cursor of its own: library lists, releases, the play queue.
#[derive(Debug)]
pub struct Paged<T> {
    pub list: Listing<T>,
    pub selected: usize,
    pub sort: Option<Sort>,
}

impl<T> Paged<T> {
    pub fn rows(&self) -> Rows<'_, T> {
        Rows { list: &self.list, selected: self.selected, sort: self.sort }
    }
}

impl<T> From<Listing<T>> for Paged<T> {
    fn from(list: Listing<T>) -> Self {
        Self { list, selected: 0, sort: None }
    }
}

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Listing::empty().into()
    }
}

impl<T> Deref for Paged<T> {
    type Target = Listing<T>;

    fn deref(&self) -> &Listing<T> {
        &self.list
    }
}

impl<T> DerefMut for Paged<T> {
    fn deref_mut(&mut self) -> &mut Listing<T> {
        &mut self.list
    }
}

pub fn rows_at<T>(list: &Listing<T>, cursor: Cursor) -> Rows<'_, T> {
    Rows { list, selected: cursor.selected, sort: cursor.sort }
}

/// Change a list and where its cursor is, together.
pub fn with_cursor<T, R>(list: &mut Listing<T>, cursor: &mut Cursor, change: impl FnOnce(&mut Paged<T>) -> R) -> R {
    let mut rows = Paged { list: std::mem::take(list), selected: cursor.selected, sort: cursor.sort };
    let result = change(&mut rows);
    (*list, cursor.selected, cursor.sort) = (rows.list, rows.selected, rows.sort);
    result
}

/// A list as one view sees it. Its filtering and order are in `filter.rs`.
pub struct Rows<'a, T> {
    pub list: &'a Listing<T>,
    pub selected: usize,
    pub sort: Option<Sort>,
}

/// Move a list cursor by `delta`. Wrapping past either end is allowed only once
/// the whole list is loaded (`wrap`); until then both ends are hard stops.
pub fn step(selected: usize, len: usize, delta: i32, wrap: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let target = selected as i64 + i64::from(delta);
    if wrap {
        target.rem_euclid(len as i64) as usize
    } else {
        target.clamp(0, len as i64 - 1) as usize
    }
}
