//! Reading Spotify's replies, which lose fields over time: `LiveApi` over
//! replies stored in a temp directory. Every endpoint is marked blocked, so
//! nothing here can reach the network, and asking Spotify shows as an error.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::FutureExt;
use librespot::oauth::OAuthToken;
use reqwest::StatusCode;
use serde_json::{json, Value};

use crate::adapters::api::{releases_query, split_pages, tracks_query, LiveApi};
use crate::adapters::auth::{cache_key, read_refresh, WebAuth};
use crate::adapters::disk_cache::{DiskCache, Fresh};
use crate::adapters::vault::Vault;
use crate::app::model::{ReleaseKind, SearchCategory, SearchResults, LIKED_URI};
use crate::app::ports::{PortError, PortResult, SpotifyApi, PAGE};
use crate::gate::RateGate;

const ID: &str = "0123456789012345678901";

struct Replies {
    dir: PathBuf,
    disk: DiskCache,
}

impl Replies {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("spotui-replies-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let disk = DiskCache::open(&dir.join("cache"));
        let endpoints = [
            "/me",
            "/me/tracks",
            "/me/playlists",
            "/me/following",
            "/me/albums",
            "/search",
            "/albums/{id}",
            "/artists/{id}/albums",
            "/playlists/{id}/items",
        ];
        let far = u64::from(u32::MAX);
        let blocks: Value =
            endpoints.iter().map(|e| (e.to_string(), json!(far))).collect::<serde_json::Map<_, _>>().into();
        std::fs::write(dir.join("rate_limits.json"), blocks.to_string()).unwrap();
        Self { dir, disk }
    }

    fn store(&self, path: &str, query: &[(&str, String)], body: Value) {
        self.disk.put(&cache_key(path, query), Fresh::For(Duration::MAX), &body);
    }

    fn api(&self) -> LiveApi {
        let token = OAuthToken {
            access_token: String::new(),
            refresh_token: String::new(),
            expires_at: Instant::now() + Duration::from_secs(3600),
            token_type: String::new(),
            scopes: vec![],
        };
        LiveApi::new(Arc::new(WebAuth::new(
            String::new(),
            token,
            &self.dir,
            Arc::new(RateGate::new()),
            Arc::new(Vault::open(None, &self.dir)),
        )))
    }
}

fn page(limit: u32, offset: u32) -> Vec<(&'static str, String)> {
    vec![("limit", limit.to_string()), ("offset", offset.to_string())]
}

fn now<T>(answer: impl std::future::Future<Output = PortResult<T>>) -> T {
    answer.now_or_never().expect("nothing to wait for").expect("read from disk")
}

#[test]
fn lists_survive_missing_and_null_fields() {
    let r = Replies::new("fields");
    let album = format!("/albums/{ID}");
    r.store("/me/tracks", &page(1, 0), json!({"items": [], "total": 2}));
    r.store(
        "/me/albums",
        &page(PAGE, 0),
        json!({"total": 2, "items": [
            {"album": {"id": "a"}},
            {"album": {"id": "b", "name": null, "artists": null, "images": null, "total_tracks": null}},
        ]}),
    );
    r.store(
        "/me/following",
        &[("type", "artist".into()), ("limit", PAGE.to_string())],
        json!({
            "artists": {"total": 2, "items": [{"id": "a"}, {"id": "b", "name": null}]}
        }),
    );
    r.store(
        &album,
        &[],
        json!({"name": null, "images": null, "tracks": {"total": 2, "items": [
            {"id": "a"},
            {"uri": "spotify:track:b", "name": null, "artists": null, "album": null, "duration_ms": null},
        ]}}),
    );
    r.store(
        &format!("/artists/{ID}/albums"),
        &releases_query(None, 0),
        json!({"total": 2, "items": [
            {"id": "a", "album_type": "single"},
            {"id": "b", "album_type": null, "release_date": null, "total_tracks": null, "images": null},
        ]}),
    );
    let search = [("q", "x".into()), ("type", "track".into()), ("limit", "10".into()), ("offset", "0".into())];
    r.store(
        "/search",
        &search,
        json!({"tracks": {"total": 2, "items": [{"id": "a"}, {"id": "b", "artists": null, "is_playable": false}]}}),
    );

    let api = r.api();
    assert_eq!(now(api.albums(0, PAGE)).items.len(), 2);
    assert_eq!(now(api.artists(None, PAGE)).items.len(), 2);
    let tracks = now(api.tracks(&format!("spotify:album:{ID}"), 0, PAGE)).items;
    assert_eq!(tracks.iter().map(|t| t.uri.as_str()).collect::<Vec<_>>(), ["spotify:track:a", "spotify:track:b"]);
    let releases = now(api.artist_releases(&format!("spotify:artist:{ID}"), None, 0)).items;
    assert_eq!(releases.iter().map(|r| r.kind).collect::<Vec<_>>(), [ReleaseKind::Single, ReleaseKind::Album]);
    let found = now(api.search("x", SearchCategory::Songs, 0)).results;
    assert!(matches!(found, SearchResults::Tracks(t) if t.len() == 2 && t[0].playable && !t[1].playable));
}

#[test]
fn playlists_keep_their_counts_and_only_what_can_open() {
    let r = Replies::new("playlists");
    r.store("/me", &[], json!({"id": "me"}));
    r.store("/me/tracks", &page(1, 0), json!({"total": 7}));
    r.store(
        "/me/playlists",
        &page(PAGE, 0),
        json!({"total": 4, "items": [
            {"id": "new", "owner": {"id": "me"}, "items": {"total": 3}, "tracks": null},
            {"id": "old", "owner": {"id": "me"}, "tracks": {"total": 5}},
            {"id": "shared", "owner": {"id": "them"}, "collaborative": true},
            {"id": "followed", "owner": null, "collaborative": null},
        ]}),
    );
    let lists = now(r.api().playlists(0, PAGE, false)).items;
    let got: Vec<_> = lists.iter().map(|p| (p.uri.as_str(), p.track_count, p.owned)).collect();
    assert_eq!(
        got,
        [
            (LIKED_URI, 7, true),
            ("spotify:playlist:new", 3, true),
            ("spotify:playlist:old", 5, true),
            ("spotify:playlist:shared", 0, false),
        ]
    );
}

#[test]
fn a_refresh_never_takes_a_stored_answer() {
    let r = Replies::new("refresh");
    r.store("/me", &[], json!({"id": "me"}));
    r.store("/me/tracks", &page(1, 0), json!({"total": 7}));
    let list = json!({"total": 1, "items": [{"id": "p", "owner": {"id": "me"}}]});
    r.store("/me/playlists", &page(PAGE, 0), list);
    let api = r.api();
    assert_eq!(now(api.playlists(0, PAGE, false)).items.len(), 2, "stored");
    // Asking Spotify is an error here.
    assert!(api.playlists(0, PAGE, true).now_or_never().unwrap().is_err());
    for uri in [LIKED_URI, "spotify:playlist:p"] {
        assert!(api.playlist_now(&uri.to_string()).now_or_never().unwrap().is_err(), "{uri}");
    }
}

#[test]
fn an_update_cut_short_never_pays_twice_for_what_it_read() {
    let r = Replies::new("update");
    r.store("/me", &[], json!({"id": "me"}));
    r.store("/me/tracks", &page(1, 0), json!({"total": 0}));
    let list = json!({"total": 1, "items": [{"id": ID, "owner": {"id": "me"}, "snapshot_id": "v2"}]});
    r.store("/me/playlists", &page(PAGE, 0), list);
    let api = r.api();
    now(api.playlists(0, PAGE, false));

    // One call's 100 songs of 130, the 4th not available, kept for v2 of the list.
    let song = |i: usize| if i == 3 { json!({"item": null}) } else { json!({"item": {"uri": format!("s{i}")}}) };
    let reply = json!({"total": 130, "items": (0..100).map(song).collect::<Vec<_>>()});
    let path = format!("/playlists/{ID}/items");
    let pages = split_pages(&reply, 0);
    assert_eq!(pages.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [0, 50]);
    for (at, body) in pages {
        let v2 = Fresh::While { tag: "v2", max: Duration::MAX };
        r.disk.put(&cache_key(&path, &tracks_query(at, PAGE)), v2, &body);
    }
    // Asking Spotify is an error here, as in the middle of a limit.
    let uri = format!("spotify:playlist:{ID}");
    let got = now(api.tracks_again(&uri, 0));
    assert_eq!((got.items.len(), got.skipped, got.total), (99, 1, 130));
    assert_eq!(now(api.tracks(&uri, 0, PAGE)).items.len(), 99, "opening it finds them too");
    let rest = now(api.tracks_again(&uri, 50));
    assert_eq!((rest.items[0].uri.as_str(), rest.items.len(), rest.offset), ("s50", 50, 50));
    assert!(api.tracks_again(&uri, 100).now_or_never().unwrap().is_err(), "only what's missing is asked for");
}

#[test]
fn a_stored_reply_that_cant_be_read_is_asked_for_again() {
    let r = Replies::new("unreadable");
    r.store("/me/albums", &page(PAGE, 0), json!({"items": "?"}));
    let asked = r.api().albums(0, PAGE).now_or_never().expect("nothing to wait for");
    let why = asked.expect_err("it can't be read").to_string();
    assert!(why.contains("paused"), "went to Spotify, not stuck on the stored one: {why}");
}

#[test]
fn a_broken_row_is_left_out_without_taking_the_list_with_it() {
    let r = Replies::new("broken-row");
    let album = |i: u32| json!({"album": {"id": i.to_string()}});
    let mut first: Vec<Value> = (0..PAGE).map(album).collect();
    first[1] = Value::Null;
    first[2] = json!({"album": {"id": null, "name": "gone"}});
    r.store("/me/albums", &page(PAGE, 0), json!({"total": PAGE + 1, "items": first}));
    r.store("/me/albums", &page(PAGE, PAGE), json!({"total": PAGE + 1, "items": [album(PAGE)]}));
    let list = now(r.api().albums(0, PAGE));
    assert_eq!((list.items.len() as u32, list.skipped), (PAGE - 1, 2), "counted, so the next page starts right");
}

#[test]
fn a_broken_release_keeps_its_place_on_the_artist_page() {
    let r = Replies::new("broken-release");
    let release = |id: &str, kind: &str| json!({"id": id, "album_type": kind});
    let rows = json!([null, release("a", "album"), release("s", "single"), {"album_type": "album"}]);
    let path = format!("/artists/{ID}/albums");
    r.store(&path, &releases_query(None, 0), json!({"total": 4, "items": rows}));
    let got = now(r.api().artist_releases(&format!("spotify:artist:{ID}"), None, 0)).items;
    let places: Vec<_> = got.iter().map(|x| (x.is_unreadable(), x.kind)).collect();
    use ReleaseKind::{Album, Single};
    assert_eq!(places, [(true, Album), (false, Album), (false, Single), (true, Single)]);
}

#[test]
fn a_page_with_nothing_readable_isnt_taken_for_an_empty_one() {
    let r = Replies::new("nothing-readable");
    r.store("/me/albums", &page(PAGE, 0), json!({"total": 1, "items": [{"album": {"uuid": "renamed"}}]}));
    let asked = r.api().albums(0, PAGE).now_or_never().expect("nothing to wait for");
    assert!(asked.is_err(), "the stored reply was taken as read");
}

#[test]
fn an_unavailable_song_doesnt_shift_the_pages_after_it() {
    let r = Replies::new("unavailable");
    let path = format!("/playlists/{ID}/items");
    let songs = |range: std::ops::Range<u32>| -> Vec<Value> {
        range.map(|i| if i == 3 { json!({"item": null}) } else { json!({"item": {"id": i.to_string()}}) }).collect()
    };
    for offset in [0, PAGE] {
        let body = json!({"total": 2 * PAGE, "items": songs(offset..offset + PAGE)});
        r.store(&path, &tracks_query(offset, PAGE), body);
    }
    let list = now(r.api().tracks(&format!("spotify:playlist:{ID}"), 0, PAGE));
    assert_eq!((list.items.len() as u32, list.skipped), (2 * PAGE - 1, 1), "both stored pages");
}

#[test]
fn liked_songs_is_read_again_when_one_was_liked_and_another_removed() {
    let r = Replies::new("liked");
    let song = |id: &str| json!({"track": {"uri": format!("spotify:track:{id}"), "name": id}});
    let newest = |id: &str| r.store("/me/tracks", &page(1, 0), json!({"items": [song(id)], "total": 2}));
    let api = |r: &Replies| r.api().tracks(&LIKED_URI.to_string(), 0, PAGE).now_or_never().unwrap();
    newest("b");
    let tag = Fresh::While { tag: "2 spotify:track:b", max: Duration::MAX };
    r.disk.put(&cache_key("/me/tracks", &page(PAGE, 0)), tag, &json!({"items": [song("b"), song("a")], "total": 2}));
    assert_eq!(api(&r).unwrap().items.len(), 2, "unchanged: from disk");

    newest("c");
    assert!(api(&r).is_err(), "same count, another song: Spotify is asked");
}

#[test]
fn a_stored_cover_is_not_downloaded_again() {
    let r = Replies::new("cover");
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(4, 4).write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
    // Nothing listens there: only the disk can answer.
    let url = "http://127.0.0.1:1/cover".to_string();
    r.disk.put_cover(&url, jpeg.get_ref());
    let cover = r.api().cover(&url).now_or_never().expect("asked the network").unwrap();
    assert!(cover.from_disk);
}

#[test]
fn only_a_refused_login_asks_for_a_new_one() {
    let read = |status: u16, body: &str| read_refresh(StatusCode::from_u16(status).unwrap(), body, "old");
    assert!(matches!(read(400, r#"{"error":"invalid_grant"}"#), Err(PortError::Unauthorized)));
    assert!(matches!(read(400, r#"{"error":"invalid_client"}"#), Err(PortError::ClientRefused)));
    for (status, body) in [(429, ""), (503, "<html>"), (200, "<html>")] {
        assert!(!matches!(read(status, body), Ok(_) | Err(PortError::Unauthorized)), "{status} {body}");
    }
    let kept = read(200, r#"{"access_token":"a","expires_in":3600}"#).unwrap();
    assert_eq!(kept.refresh_token, "old", "none sent back: the old one still works");
    let replaced = read(200, r#"{"access_token":"a","refresh_token":"new"}"#).unwrap();
    assert_eq!(replaced.refresh_token, "new");
}
