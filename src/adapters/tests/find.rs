//! Reading a whole list to find something by name.

use futures_util::FutureExt;

use crate::adapters::find::read_all;
use crate::app::ports::{Page, PortError, PortResult};

/// `read_all` over stored numbers, `per` a page; returns them and the calls.
fn read(all: &[u32], total: u32, per: usize) -> (Vec<u32>, usize) {
    let mut calls = 0;
    let got = read_all(|have: &[u32], _| {
        calls += 1;
        let items = all.iter().skip(have.len()).take(per).copied().collect();
        std::future::ready(Ok(Page { items, offset: have.len() as u32, total, skipped: 0 }))
    })
    .now_or_never()
    .expect("nothing to wait for");
    (got.expect("no failure"), calls)
}

#[test]
fn every_page_is_read_once() {
    let all: Vec<u32> = (0..120).collect();
    assert_eq!(read(&all, 120, 50), (all, 3));
}

#[test]
fn an_empty_or_short_list_ends() {
    assert_eq!(read(&[], 0, 50), (vec![], 1));
    assert_eq!(read(&[1, 2], 5, 50), (vec![1, 2], 2), "fewer items than its total says");
}

#[test]
fn a_failed_page_fails_it_all() {
    let got: PortResult<Vec<u32>> = read_all(|have: &[u32], _| {
        std::future::ready(if have.is_empty() {
            Ok(Page { items: vec![1], offset: 0, total: 2, skipped: 0 })
        } else {
            Err(PortError::Other("offline".into()))
        })
    })
    .now_or_never()
    .expect("nothing to wait for");
    assert!(got.is_err(), "half a list can't say a name isn't there");
}
