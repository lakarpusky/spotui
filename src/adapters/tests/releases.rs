//! Rebuilding an artist's releases from the pages stored on disk.

use std::collections::HashMap;

use crate::adapters::api::assemble_releases;
use crate::app::model::{Release, ReleaseKind};

fn release(id: &str, kind: ReleaseKind) -> Release {
    Release { uri: format!("spotify:album:{id}"), name: id.into(), kind, year: None, track_count: 10, cover_url: None }
}

fn run(prefix: &str, kind: ReleaseKind, range: std::ops::Range<usize>) -> Vec<Release> {
    range.map(|i| release(&format!("{prefix}{i}"), kind)).collect()
}

/// Stored pages, keyed by (listing, offset).
type Disk = HashMap<(Option<ReleaseKind>, u32), (Vec<Release>, u32)>;

fn ids(page: &crate::app::ports::Page<Release>) -> Vec<String> {
    page.items.iter().map(|r| r.name.clone()).collect()
}

#[test]
fn the_all_releases_listing_carries_on_through_a_groups_stored_pages() {
    use ReleaseKind::*;
    // :all read 10 albums; :albums read the other 5 (with their own total); :all then read on.
    let mut disk = Disk::new();
    disk.insert((None, 0), (run("a", Album, 0..10), 22));
    disk.insert((Some(Album), 10), (run("a", Album, 10..15), 15));
    disk.insert((None, 15), (run("s", Single, 0..7), 22));
    let page = assemble_releases(None, |g, off| disk.get(&(g, off)).cloned()).expect("first page stored");
    assert_eq!(page.items.len(), 22, "{:?}", ids(&page));
    assert_eq!(page.total, 22);
    assert_eq!(ids(&page)[14..16], ["a14", "s0"]);
}

#[test]
fn a_missing_page_ends_the_listing_short_never_wrong() {
    use ReleaseKind::*;
    let mut disk = Disk::new();
    disk.insert((None, 0), (run("a", Album, 0..10), 30));
    disk.insert((Some(Album), 12), (run("a", Album, 12..20), 20));
    let page = assemble_releases(None, |g, off| disk.get(&(g, off)).cloned()).expect("first page stored");
    assert_eq!(page.items.len(), 10, "albums 10 and 11 aren't stored: stop there");
}

#[test]
fn a_group_listing_reads_only_its_own_pages() {
    use ReleaseKind::*;
    let mut disk = Disk::new();
    disk.insert((Some(Single), 0), (run("s", Single, 0..10), 25));
    disk.insert((None, 10), (run("x", Compilation, 0..10), 40));
    let page = assemble_releases(Some(Single), |g, off| disk.get(&(g, off)).cloned()).expect("stored");
    assert_eq!(page.items.len(), 10);
}

#[test]
fn an_artist_with_no_releases_is_cached_too() {
    let mut disk = Disk::new();
    disk.insert((None, 0), (vec![], 0));
    let page = assemble_releases(None, |g, off| disk.get(&(g, off)).cloned());
    assert!(page.is_some_and(|p| p.items.is_empty() && p.total == 0), "no call for an empty discography");
}
