//! An artist page as the user left it.

use crate::app::model::{Release, ReleaseKind, Uri};
use crate::app::nav::filter::{shows, ReleaseFilter, Sort};
use crate::app::store::{Discography, Listing};
use std::ops::Deref;

/// An artist page as the user left it; its releases are in the store.
pub struct ArtistPage {
    pub uri: Uri,
    /// From the row it was opened from (library or search): no call.
    pub name: String,
    /// Index into `choices()`.
    pub selected: usize,
    pub filter: ReleaseFilter,
    /// Name filter (`:/text`), on top of `filter`.
    pub name_filter: String,
    /// `:sort`, over what the filters keep.
    pub sort: Option<Sort>,
}

/// A page with its releases: what the filters make of them.
pub struct ArtistShown<'a> {
    pub page: &'a ArtistPage,
    pub data: &'a Discography,
}

impl Deref for ArtistShown<'_> {
    type Target = ArtistPage;

    fn deref(&self) -> &ArtistPage {
        self.page
    }
}

impl<'a> ArtistShown<'a> {
    pub fn source(&self) -> Option<ReleaseKind> {
        self.data.source(self.page.filter)
    }

    pub fn shown(&self) -> Option<&'a Listing<Release>> {
        self.data.shown(self.page.filter)
    }

    pub fn shown_read(&self) -> bool {
        self.data.shown_read(self.page.filter)
    }

    pub fn fully_loaded(&self) -> bool {
        self.data.fully_loaded(self.page.filter)
    }

    pub fn total_known(&self) -> bool {
        self.data.total_known(self.page.filter)
    }

    /// Indexes into `shown()` in display order: albums, singles & EPs,
    /// compilations; filtered, only what the filter keeps. Sorted, once all of
    /// that is here.
    pub fn choices(&self) -> Vec<usize> {
        let Some(list) = self.shown() else { return vec![] };
        let keeps = |r: &Release| self.filter.keeps(r) && shows(r, &self.name_filter);
        let mut idx: Vec<usize> = (0..list.items.len()).filter(|&i| keeps(&list.items[i])).collect();
        if self.filter == ReleaseFilter::All {
            let rank = |k: ReleaseKind| ReleaseKind::ORDER.iter().position(|o| *o == k);
            idx.sort_by_key(|&i| rank(list.items[i].kind));
        }
        if let Some(sort) = self.sort.filter(|_| self.fully_loaded()) {
            idx.sort_by(|&a, &b| sort.order(&list.items[a], &list.items[b]));
        }
        idx
    }
}

impl ArtistPage {
    pub fn new(uri: Uri, name: String) -> Self {
        Self { uri, name, selected: 0, filter: ReleaseFilter::All, name_filter: String::new(), sort: None }
    }

    pub fn with<'a>(&'a self, data: &'a Discography) -> ArtistShown<'a> {
        ArtistShown { page: self, data }
    }

    pub fn select(&mut self, data: &Discography, uri: &str) {
        let shown = self.with(data);
        let Some(list) = shown.shown() else { return };
        if let Some(i) = shown.choices().iter().position(|&i| list.items[i].uri == uri) {
            self.selected = i;
        }
    }

    /// Move by card rows in a `cols`-wide grid, keeping the column.
    pub fn move_rows(&mut self, data: &Discography, rows: i32, cols: usize) {
        let shown = self.with(data);
        let (n, wrap) = (shown.choices().len(), shown.fully_loaded());
        if n == 0 {
            return;
        }
        let cols = cols.max(1);
        let mut i = self.selected.min(n - 1);
        for _ in 0..rows.unsigned_abs() {
            let col = i % cols;
            i = if rows > 0 {
                if i / cols + 1 < n.div_ceil(cols) {
                    (i + cols).min(n - 1)
                } else if wrap {
                    col
                } else {
                    break;
                }
            } else if i >= cols {
                i - cols
            } else if wrap {
                ((n - 1) / cols * cols + col).min(n - 1)
            } else {
                break;
            };
        }
        self.selected = i;
    }
}
