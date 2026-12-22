//! The disk cache's freshness rules, against a temp directory.

use std::time::Duration;

use crate::adapters::disk_cache::{DiskCache, Fresh};

fn cache() -> DiskCache {
    let dir = std::env::temp_dir().join(format!(
        "spotui-cache-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    DiskCache::open(&dir)
}

const DAY: Duration = Duration::from_secs(86_400);

#[test]
fn a_stored_answer_comes_back_while_fresh() {
    let c = cache();
    let body = serde_json::json!({"total": 3});
    c.put("/me/tracks?limit=1", Fresh::For(DAY), &body);
    assert_eq!(c.get("/me/tracks?limit=1", Fresh::For(DAY)), Some(body));
    assert_eq!(c.get("/me/tracks?limit=1", Fresh::For(Duration::ZERO)), None, "too old");
    assert_eq!(c.get("/me/tracks?limit=2", Fresh::For(DAY)), None, "another request");
}

#[test]
fn a_tagged_answer_counts_only_while_the_tag_matches() {
    let c = cache();
    let body = serde_json::json!({"items": []});
    c.put("/playlists/x/items", Fresh::While { tag: "snap1", max: DAY }, &body);
    assert!(c.get("/playlists/x/items", Fresh::While { tag: "snap1", max: DAY }).is_some());
    assert!(c.get("/playlists/x/items", Fresh::While { tag: "snap2", max: DAY }).is_none(), "playlist changed");
}

#[test]
fn refetch_skips_the_cache() {
    let c = cache();
    c.put("/me/playlists", Fresh::For(DAY), &serde_json::json!({}));
    assert!(c.get("/me/playlists", Fresh::Refetch).is_none());
}
