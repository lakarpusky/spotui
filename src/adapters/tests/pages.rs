//! Rebuilding a library list from the pages stored on disk.

use crate::adapters::api::assemble_pages;

/// Stored pages of 2 of `total`, `stored` pages deep.
fn read(stored: usize, total: u32) -> impl Fn(usize) -> Option<(Vec<u32>, u32)> {
    move |offset| (offset / 2 < stored).then(|| ((offset as u32..(offset as u32 + 2).min(total)).collect(), total))
}

#[test]
fn every_stored_page_comes_back_at_once() {
    let r = read(3, 6);
    let page = assemble_pages(r(0), |have| r(have.len())).unwrap();
    assert_eq!(page.items, [0, 1, 2, 3, 4, 5]);
    assert_eq!(page.total, 6);
}

#[test]
fn a_missing_page_ends_it_early() {
    let r = read(2, 6);
    let page = assemble_pages(r(0), |have| r(have.len())).unwrap();
    assert_eq!(page.items, [0, 1, 2, 3], "the rest is read when scrolled to");
}

#[test]
fn nothing_stored_means_a_fetch() {
    let r = read(0, 6);
    assert!(assemble_pages(r(0), |have| r(have.len())).is_none());
}
