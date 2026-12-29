//! An artist's releases as Spotify's pages brought them: all of them, and each
//! filter group read on its own.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::Listing;
use crate::app::model::{Release, ReleaseKind};
use crate::app::nav::filter::ReleaseFilter;
use crate::app::ports::Page;

#[derive(Default)]
pub struct Discography {
    pub releases: Listing<Release>,
    releases_at: Option<Instant>,
    /// Each filter group's own list, and when its first page came.
    groups: HashMap<ReleaseKind, (Listing<Release>, Option<Instant>)>,
    /// Seeded groups still waiting for Spotify's own total.
    seeded: HashSet<ReleaseKind>,
}

/// Page 0 replaces the list; any other page must continue it or is dropped.
fn add_page(list: &mut Listing<Release>, at: &mut Option<Instant>, page: Page<Release>) {
    if page.offset == 0 {
        list.items.clear();
        *at = Some(Instant::now());
    } else if page.offset as usize != list.items.len() {
        list.loading = false;
        return;
    }
    list.absorb(page);
}

impl Discography {
    const RELEASES_TTL: Duration = Duration::from_secs(24 * 60 * 60);

    /// Where `filter` reads (`None`: the all-releases list). What's here comes
    /// first; its group is fetched only when nothing of its kind is loaded.
    pub fn source(&self, filter: ReleaseFilter) -> Option<ReleaseKind> {
        let kind = filter.group()?;
        let read = self.releases_at.is_some();
        let rank = |k: ReleaseKind| ReleaseKind::ORDER.iter().position(|o| *o == k);
        let kind_all_in = self.releases.items.iter().any(|r| rank(r.kind) > rank(kind));
        if read && (!self.releases.has_more() || kind_all_in) {
            return None;
        }
        if self.groups.get(&kind).is_some_and(|(list, at)| at.is_some() || list.loading) {
            return Some(kind);
        }
        if read && self.releases.items.iter().any(|r| filter.keeps(r)) {
            return None;
        }
        Some(kind)
    }

    pub fn shown_read(&self, filter: ReleaseFilter) -> bool {
        match self.source(filter) {
            None => self.releases_at.is_some(),
            Some(kind) => self.groups.get(&kind).is_some_and(|(_, at)| at.is_some()),
        }
    }

    /// Missing, or past its TTL.
    pub fn stale(&self, filter: ReleaseFilter) -> bool {
        let at = match self.source(filter) {
            None => self.releases_at,
            Some(kind) => self.groups.get(&kind).and_then(|(_, at)| *at),
        };
        !matches!(at, Some(at) if at.elapsed() < Self::RELEASES_TTL)
    }

    /// `None` for a group not fetched yet.
    pub fn shown(&self, filter: ReleaseFilter) -> Option<&Listing<Release>> {
        match self.source(filter) {
            None => Some(&self.releases),
            Some(kind) => self.groups.get(&kind).map(|(list, _)| list),
        }
    }

    pub fn shown_mut(&mut self, filter: ReleaseFilter) -> &mut Listing<Release> {
        match self.source(filter) {
            None => &mut self.releases,
            Some(kind) => &mut self.groups.entry(kind).or_default().0,
        }
    }

    /// Nothing more of the filter's kind to fetch. Spotify lists the groups in
    /// order (albums, singles, compilations), so in the all-releases list a kind
    /// is complete once a later one shows up.
    pub fn fully_loaded(&self, filter: ReleaseFilter) -> bool {
        let Some(list) = self.shown(filter) else { return false };
        if !list.has_more() {
            return true;
        }
        match (self.source(filter), filter.group()) {
            (None, Some(kind)) => {
                let rank = |k: ReleaseKind| ReleaseKind::ORDER.iter().position(|o| *o == k);
                list.items.iter().any(|r| rank(r.kind) > rank(kind))
            }
            _ => false,
        }
    }

    /// Start the filter's group from its releases already loaded, to fetch on and
    /// get its exact total. Until then the all-releases total stands in, so a
    /// failed call doesn't look complete.
    pub fn seed_group(&mut self, kind: ReleaseKind) {
        let items: Vec<Release> = self.releases.items.iter().filter(|r| r.kind == kind).cloned().collect();
        let list = Listing::of(items, self.releases.total);
        self.groups.insert(kind, (list, self.releases_at));
        self.seeded.insert(kind);
    }

    /// `total` is Spotify's own, not the seed's stand-in.
    pub fn total_known(&self, filter: ReleaseFilter) -> bool {
        self.source(filter).is_none_or(|kind| !self.seeded.contains(&kind))
    }

    pub fn stop_loading(&mut self, group: Option<ReleaseKind>) {
        let list = match group {
            None => Some(&mut self.releases),
            Some(kind) => self.groups.get_mut(&kind).map(|(list, _)| list),
        };
        if let Some(list) = list {
            list.loading = false;
        }
    }

    /// When its releases were fetched; the oldest page leaves the cache first.
    pub fn fetched_at(&self) -> Option<Instant> {
        self.releases_at
    }

    pub fn add_releases(&mut self, group: Option<ReleaseKind>, page: Page<Release>) {
        match group {
            None => add_page(&mut self.releases, &mut self.releases_at, page),
            Some(kind) => {
                let (list, at) = self.groups.entry(kind).or_default();
                let continues = page.offset == 0 || page.offset as usize == list.items.len();
                add_page(list, at, page);
                if continues {
                    self.seeded.remove(&kind);
                }
            }
        }
        self.sync_groups();
    }

    /// Whichever list has read further fills in the other (same order), so a
    /// filter switch never refetches. Only between fresh lists, one a prefix of the other.
    fn sync_groups(&mut self) {
        let fresh = |at: Option<Instant>| at.is_some_and(|t| t.elapsed() < Self::RELEASES_TTL);
        if !fresh(self.releases_at) {
            return;
        }
        for (kind, (group, at)) in self.groups.iter_mut() {
            if !fresh(*at) {
                continue;
            }
            let mine: Vec<Release> = self.releases.items.iter().filter(|r| r.kind == *kind).cloned().collect();
            let n = mine.len().min(group.items.len());
            if mine[..n].iter().zip(&group.items[..n]).any(|(a, b)| a.uri != b.uri) {
                continue;
            }
            if group.items.len() > mine.len() {
                // Only if the all-releases list ends inside this kind.
                if self.releases.items.last().is_some_and(|r| r.kind == *kind) {
                    self.releases.items.extend(group.items[mine.len()..].iter().cloned());
                }
            } else {
                group.items.extend(mine.into_iter().skip(n));
            }
        }
    }

    /// A release on this page, from any list read.
    pub fn release(&self, uri: &str) -> Option<&Release> {
        let groups = self.groups.values().flat_map(|(list, _)| &list.items);
        self.releases.items.iter().chain(groups).find(|r| r.uri == uri)
    }

    #[cfg(test)]
    pub fn age(&mut self, by: Duration) {
        if let Some(at) = &mut self.releases_at {
            *at -= by;
        }
    }
}
