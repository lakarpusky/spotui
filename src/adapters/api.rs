//! Parses only the fields spotui uses, so Spotify's field restrictions never break
//! it. Playback is librespot's, in `player.rs`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Method;
use serde::de::{DeserializeOwned, Deserializer};
use serde::Deserialize;
use serde_json::json;

use crate::app::model::{
    Album, Artist, Cover, Playlist, Release, ReleaseKind, SearchCategory, SearchResults, Track, Uri, LIKED_URI,
};

/// Covers are downscaled to this on decode: half-blocks need no more.
const COVER_SIDE: u32 = 64;
use crate::app::ports::{
    LengthPage, LikedNow, Page, PortError, PortResult, SearchPage, SpotifyApi, LENGTH_MAX_TRACKS, PAGE,
};
use crate::gate::{BACKGROUND, UPDATE};

/// Spotify rejects search offsets past 1000, so treat that as the end.
const SEARCH_MAX: u32 = 1000;
/// Development-mode apps get at most 10 search results per request.
const SEARCH_PAGE: u32 = 10;
/// A safety cap, not Spotify's.
const PLAYLISTS_MAX: u32 = 1000;
/// `/artists/{id}/albums` caps `limit` at 10 (400 "Invalid limit" above).
const RELEASES_PAGE: u32 = 10;

use super::auth::{parse, WebAuth};
use super::disk_cache::Fresh;
use super::liked::LikedSongs;

// How long a cached answer counts, by what it holds. Every call costs
// Personal Tier quota, so anything that rarely changes is kept long.
const DAY: Duration = Duration::from_secs(86_400);
/// The playlist list, and Liked Songs' count and newest song: what tells the
/// cache whether a list changed.
const LIBRARY: Fresh = Fresh::For(Duration::from_secs(10 * 60));
/// Followed artists, saved albums, and whether an album is saved.
const FOLLOWED: Fresh = Fresh::For(Duration::from_secs(60 * 60));
/// Albums never change; neither does the user's id.
const CATALOG: Fresh = Fresh::For(Duration::from_secs(30 * 86_400));
const RELEASES: Fresh = Fresh::For(Duration::from_secs(3 * 86_400));
const SEARCH: Fresh = Fresh::For(DAY);
/// A list's items stay valid while its tag matches, up to this long.
const LIST_MAX: Duration = Duration::from_secs(30 * 86_400);
/// Where `LikedSongs` is kept among the stored answers.
const LIKED_SONGS: &str = "liked-songs";
const LIST_UNTAGGED: Fresh = Fresh::For(Duration::from_secs(10 * 60));

fn list_fresh(tag: &Option<String>) -> Fresh<'_> {
    match tag {
        Some(tag) => Fresh::While { tag, max: LIST_MAX },
        None => LIST_UNTAGGED,
    }
}

fn id_of(uri: &str) -> &str {
    uri.rsplit(':').next().unwrap_or(uri)
}

/// A playlist's tracks with only the fields we use: smaller for large ones.
pub(super) fn tracks_query(offset: u32, limit: u32) -> Vec<(&'static str, String)> {
    let mut q = page_query(offset, limit);
    q.push((
        "fields",
        "total,items(item(uri,name,duration_ms,is_playable,artists(name,id),album(id,name,images)))".to_string(),
    ));
    q
}

/// Its lengths and uris, 100 at a time: one stored copy serves both the row's
/// length and `:add`'s check.
fn lengths_query(offset: u32) -> Vec<(&'static str, String)> {
    let mut q = page_query(offset, 100);
    q.push(("fields", "total,items(item(uri,duration_ms))".to_string()));
    q
}

fn page_query(offset: u32, limit: u32) -> Vec<(&'static str, String)> {
    vec![("limit", limit.to_string()), ("offset", offset.to_string())]
}

/// A page where one broken row doesn't take the rest with it: it's `None`, and
/// still counted, as Spotify's offsets do.
#[derive(Deserialize)]
#[serde(bound(deserialize = "T: DeserializeOwned"))]
struct Listing<T> {
    #[serde(default, deserialize_with = "rows")]
    items: Vec<Option<T>>,
    #[serde(default)]
    total: u32,
}

impl<T> Default for Listing<T> {
    fn default() -> Self {
        Self { items: Vec::new(), total: 0 }
    }
}

/// Null, or without what it takes to open it, is `None`. With nothing on the
/// page readable the reply's shape has changed, which mustn't pass for empty.
fn rows<'de, D: Deserializer<'de>, T: DeserializeOwned>(de: D) -> Result<Vec<Option<T>>, D::Error> {
    let mut why = None;
    let rows: Vec<Option<T>> = Vec::<serde_json::Value>::deserialize(de)?
        .into_iter()
        .map(|row| match row {
            serde_json::Value::Null => None,
            row => T::deserialize(row).map_err(|e| why = Some(e)).ok(),
        })
        .collect();
    match why {
        Some(e) if rows.iter().all(Option::is_none) => Err(serde::de::Error::custom(e)),
        _ => Ok(rows),
    }
}

#[derive(Deserialize, Default)]
struct Named {
    #[serde(default)]
    name: String,
    #[serde(default)]
    id: Option<String>,
}

#[derive(Deserialize, Default)]
struct Total {
    #[serde(default)]
    total: u32,
}

#[derive(Deserialize)]
struct WireTrack {
    #[serde(default)]
    uri: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    artists: Vec<Named>,
    #[serde(default)]
    album: Option<WireTrackAlbum>,
    /// Not in every reply (albums leave it out).
    #[serde(default)]
    is_playable: Option<bool>,
}

#[derive(Deserialize, Default)]
struct WireTrackAlbum {
    /// Local files have none.
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Vec<WireImage>,
}

#[derive(Deserialize)]
struct WireImage {
    #[serde(default)]
    url: String,
}

/// Spotify returns images largest-first; the last is the smallest thumbnail.
fn smallest_cover(images: &[WireImage]) -> Option<String> {
    images.last().map(|i| i.url.clone()).filter(|u| !u.is_empty())
}

fn to_track(t: WireTrack) -> Track {
    let uri = t.uri.or_else(|| t.id.as_ref().map(|i| format!("spotify:track:{i}"))).unwrap_or_default();
    let (album, album_uri, cover_url) = match t.album {
        Some(a) => (a.name, a.id.map(|i| format!("spotify:album:{i}")), smallest_cover(&a.images)),
        None => (String::new(), None, None),
    };
    Track {
        // Local files and podcast episodes can't play here.
        playable: t.is_playable.unwrap_or(true) && uri.starts_with("spotify:track:"),
        uri,
        artist_uri: t.artists.first().and_then(|a| a.id.clone()).map(|i| format!("spotify:artist:{i}")),
        artists: t.artists.into_iter().map(|a| a.name).collect(),
        album,
        album_uri,
        cover_url,
        title: t.name,
        duration: Duration::from_millis(t.duration_ms),
    }
}

#[derive(Deserialize)]
struct WirePlaylist {
    id: String,
    #[serde(default)]
    collaborative: bool,
    #[serde(default)]
    name: String,
    #[serde(default)]
    owner: Named,
    /// Changes whenever the playlist does; validates its cached items.
    #[serde(default)]
    snapshot_id: Option<String>,
    /// Track count. Spotify renamed `tracks` to `items` (Feb 2026); read both.
    #[serde(default)]
    items: Total,
    #[serde(default)]
    tracks: Total,
}

#[derive(Deserialize)]
struct SavedAlbum {
    album: WireAlbum,
}
#[derive(Deserialize)]
struct WireAlbum {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    total_tracks: Option<u32>,
    #[serde(default)]
    artists: Vec<Named>,
    #[serde(default)]
    images: Vec<WireImage>,
}

/// `GET /albums/{id}`: the album's own name and art, plus its first page of
/// tracks (which, being simplified, carry no album object).
#[derive(Deserialize)]
struct WireFullAlbum {
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Vec<WireImage>,
    #[serde(default)]
    tracks: Listing<WireTrack>,
}

#[derive(Deserialize)]
struct Me {
    id: String,
}

/// `album_group` is deprecated, so the kind comes from `album_type`.
#[derive(Deserialize)]
struct WireRelease {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    album_type: String,
    #[serde(default)]
    release_date: String,
    #[serde(default)]
    total_tracks: u32,
    #[serde(default)]
    images: Vec<WireImage>,
}

/// Every group (albums first), or one `group`. The fetch and the disk peek
/// share it, so they hit one cache key.
pub(super) fn releases_query(group: Option<ReleaseKind>, offset: u32) -> Vec<(&'static str, String)> {
    let groups = match group {
        None => "album,single,compilation",
        Some(ReleaseKind::Album) => "album",
        Some(ReleaseKind::Single) => "single",
        Some(ReleaseKind::Compilation) => "compilation",
    };
    let mut q = page_query(offset, RELEASES_PAGE);
    q.push(("include_groups", groups.to_string()));
    q
}

/// Rebuild a listing from stored pages (`read(group, offset)`). Listings share
/// one order, so where the all-releases pages run out inside a kind, that
/// kind's own pages carry on. A missing page ends it early, never wrong.
pub(crate) fn assemble_releases(
    group: Option<ReleaseKind>,
    read: impl Fn(Option<ReleaseKind>, u32) -> Option<(Vec<Release>, u32)>,
) -> Option<Page<Release>> {
    let (mut items, mut total) = read(group, 0)?;
    // Past page one, an empty page means nothing more is stored.
    let next = |g, offset: usize| read(g, offset as u32).filter(|(more, _)| !more.is_empty());
    while (items.len() as u32) < total {
        if let Some((more, t)) = next(group, items.len()) {
            items.extend(more);
            total = t;
            continue;
        }
        let Some(kind) = items.last().map(|r| r.kind).filter(|_| group.is_none()) else { break };
        let have = items.iter().filter(|r| r.kind == kind).count();
        let before = items.len();
        if let Some((more, _)) = next(Some(kind), have) {
            items.extend(more.into_iter().filter(|r| r.kind == kind));
        }
        if items.len() == before {
            break;
        }
    }
    Some(Page { items, offset: 0, total, skipped: 0 })
}

/// `first` and the stored pages after it, read on while each is there (`next`
/// gets what's read so far). A missing page ends it early, never wrong.
pub(crate) fn assemble_pages<T>(
    first: Option<(Vec<T>, u32)>,
    next: impl Fn(&[T]) -> Option<(Vec<T>, u32)>,
) -> Option<Page<T>> {
    assemble_from(0, first, next)
}

fn assemble_from<T>(
    offset: u32,
    first: Option<(Vec<T>, u32)>,
    next: impl Fn(&[T]) -> Option<(Vec<T>, u32)>,
) -> Option<Page<T>> {
    let (mut items, total) = first?;
    while offset + (items.len() as u32) < total {
        match next(&items).filter(|(more, _)| !more.is_empty()) {
            Some((more, _)) => items.extend(more),
            None => break,
        }
    }
    Some(Page { items, offset, total, skipped: 0 })
}

fn playlist_songs(p: Listing<PlaylistItem>) -> (Vec<Option<Track>>, u32) {
    (p.items.into_iter().map(|i| i.and_then(|i| i.item).map(to_track)).collect(), p.total)
}

/// A playlist reply from `offset` as the pages opening it would have got.
pub(super) fn split_pages(reply: &serde_json::Value, offset: u32) -> Vec<(u32, serde_json::Value)> {
    let Some(items) = reply["items"].as_array() else { return vec![] };
    let pages = items.chunks(PAGE as usize).enumerate();
    pages.map(|(i, rows)| (offset + i as u32 * PAGE, json!({ "total": reply["total"], "items": rows }))).collect()
}

fn cant_open(e: PortError) -> PortError {
    match e {
        PortError::Http { status: 403, .. } => {
            PortError::Other("Spotify only lets this app open playlists you own or collaborate on.".into())
        }
        PortError::Http { status: 404, .. } => {
            PortError::Other("Spotify doesn't let this app open its own editorial playlists.".into())
        }
        e => e,
    }
}

fn to_artists(res: Followed) -> (Vec<Option<Artist>>, u32) {
    let total = res.artists.total;
    let artist = |a: Named| a.id.map(|id| Artist { uri: format!("spotify:artist:{id}"), name: a.name });
    (res.artists.items.into_iter().map(|a| a.and_then(artist)).collect(), total)
}

fn to_albums(page: Listing<SavedAlbum>) -> (Vec<Option<Album>>, u32) {
    let album = |s: SavedAlbum| Album {
        uri: format!("spotify:album:{}", s.album.id),
        name: s.album.name,
        artist: s.album.artists.into_iter().map(|a| a.name).collect::<Vec<_>>().join(", "),
        cover_url: smallest_cover(&s.album.images),
        track_count: s.album.total_tracks,
    };
    (page.items.into_iter().map(|s| s.map(album)).collect(), page.total)
}

/// A broken row keeps its place. It takes the kind of the group asked for, else
/// of the row before it, since Spotify lists group by group.
fn to_releases(rows: Vec<Option<WireRelease>>, group: Option<ReleaseKind>) -> Vec<Release> {
    let rows: Vec<Option<Release>> = rows.into_iter().map(|r| r.map(to_release)).collect();
    // One ahead of the first readable row takes that one's kind.
    let mut kind = group.or_else(|| rows.iter().flatten().next().map(|r| r.kind)).unwrap_or(ReleaseKind::Album);
    let place = |row: Option<Release>| match row {
        Some(release) => {
            kind = release.kind;
            release
        }
        None => Release::unreadable(kind),
    };
    rows.into_iter().map(place).collect()
}

fn to_release(r: WireRelease) -> Release {
    let kind = match r.album_type.as_str() {
        "single" => ReleaseKind::Single,
        "compilation" => ReleaseKind::Compilation,
        _ => ReleaseKind::Album,
    };
    Release {
        uri: format!("spotify:album:{}", r.id),
        name: r.name,
        kind,
        year: r.release_date.get(..4).and_then(|y| y.parse().ok()),
        track_count: r.total_tracks,
        cover_url: smallest_cover(&r.images),
    }
}

#[derive(Deserialize)]
struct SavedTrack {
    /// Null when the song is unavailable.
    #[serde(default)]
    track: Option<WireTrack>,
}
#[derive(Deserialize)]
struct PlaylistItem {
    /// Null when the item is unavailable. (The deprecated `track` twin is ignored.)
    #[serde(default)]
    item: Option<WireTrack>,
}

#[derive(Deserialize)]
struct Followed {
    artists: Listing<Named>,
}

/// Rows as a page, the unavailable and unreadable ones left out but counted.
fn available<T>(rows: Page<Option<T>>) -> Page<T> {
    let count = rows.items.len();
    let items: Vec<T> = rows.items.into_iter().flatten().collect();
    Page { skipped: (count - items.len()) as u32, items, offset: rows.offset, total: rows.total }
}

fn decode_cover(bytes: &[u8]) -> Option<Cover> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = image::imageops::resize(&img.to_rgb8(), COVER_SIDE, COVER_SIDE, image::imageops::FilterType::Triangle);
    let pixels = small.pixels().map(|p| (p[0], p[1], p[2])).collect();
    Some(Cover { side: COVER_SIDE as u16, pixels, from_disk: false })
}

fn liked_rows(p: Listing<SavedTrack>) -> (Vec<Option<Track>>, u32) {
    (p.items.into_iter().map(|s| s.and_then(|s| s.track).map(to_track)).collect(), p.total)
}

fn rest_of(all: LikedSongs, offset: u32) -> Page<Track> {
    let total = all.count();
    let items = all.into_rows().into_iter().skip(offset as usize).collect();
    available(Page { items, offset, total, skipped: 0 })
}

/// What tells Liked Songs changed: its count and its newest song. The count
/// alone misses one song liked and another removed.
#[derive(Clone)]
struct Liked {
    total: u32,
    newest: String,
}

impl Liked {
    fn read(page: Listing<SavedTrack>) -> Self {
        let newest = page.items.into_iter().next().flatten().and_then(|s| s.track).and_then(|t| t.uri);
        let newest = newest.unwrap_or_default();
        Self { total: page.total, newest }
    }

    fn tag(&self) -> String {
        format!("{} {}", self.total, self.newest)
    }

    /// After a song was liked (it goes on top) or removed. With the newest
    /// gone, the next one isn't known here.
    fn edited(&self, uri: &str, added: bool) -> Option<Self> {
        if added {
            return Some(Self { total: self.total + 1, newest: uri.to_string() });
        }
        (self.newest != uri).then(|| Self { total: self.total.saturating_sub(1), newest: self.newest.clone() })
    }
}

pub struct LiveApi {
    auth: Arc<WebAuth>,
    me: tokio::sync::OnceCell<String>,
    /// Each playlist's `snapshot_id` from the latest playlist list, by id.
    snapshots: std::sync::Mutex<std::collections::HashMap<String, String>>,
    /// Liked Songs as last read or edited; `None` when that isn't known.
    liked: std::sync::Mutex<Option<Liked>>,
    /// Set after a write, so the next playlist list is fetched fresh.
    library_changed: std::sync::atomic::AtomicBool,
}

impl LiveApi {
    /// `None` without its first page. Never a call.
    fn cached_releases(&self, path: &str, group: Option<ReleaseKind>) -> Option<Page<Release>> {
        assemble_releases(group, |g, offset| {
            let page: Listing<WireRelease> = self.auth.cached_json(path, &releases_query(g, offset), RELEASES)?;
            Some((to_releases(page.items, g), page.total))
        })
    }

    pub fn new(auth: Arc<WebAuth>) -> Self {
        Self {
            auth,
            me: tokio::sync::OnceCell::new(),
            snapshots: Default::default(),
            liked: Default::default(),
            library_changed: Default::default(),
        }
    }

    /// After a library change, the stored lists it touched are dropped, so
    /// neither this session nor the next start reads the old ones.
    fn library_edited(&self, uri: &str, added: bool) {
        self.auth.forget("/me/library/contains", &[("uris", uri.to_string())]);
        let kind = uri.split(':').nth(1).unwrap_or_default();
        match kind {
            "track" => {
                if let Ok(mut liked) = self.liked.lock() {
                    *liked = liked.as_ref().and_then(|l| l.edited(uri, added));
                }
                self.forget_pages("/me/tracks", |o| page_query(o, PAGE));
                self.forget_playlists();
            }
            "playlist" => self.forget_playlists(),
            "album" => self.forget_pages("/me/albums", |o| page_query(o, PAGE)),
            "artist" => {
                // Cursor-paged: follow the stored chain.
                let mut after: Option<String> = None;
                loop {
                    let mut q = vec![("type", "artist".to_string()), ("limit", PAGE.to_string())];
                    q.extend(after.clone().map(|id| ("after", id)));
                    let next = self
                        .auth
                        .cached_json::<Followed>("/me/following", &q, Fresh::For(Duration::MAX))
                        .and_then(|f| f.artists.items.into_iter().rev().flatten().find_map(|a| a.id));
                    if !self.auth.forget("/me/following", &q) {
                        break;
                    }
                    match next {
                        Some(id) => after = Some(id),
                        None => break,
                    }
                }
            }
            _ => {}
        }
    }

    /// The snapshot in the reply makes the playlist's stored pages stale at once.
    fn playlist_edited(&self, playlist: &str, reply: &serde_json::Value) {
        if let (Some(snap), Ok(mut snaps)) = (reply.get("snapshot_id").and_then(|s| s.as_str()), self.snapshots.lock())
        {
            snaps.insert(id_of(playlist).to_string(), snap.to_string());
        }
        self.forget_playlists();
    }

    /// The playlist list and Liked Songs' count.
    fn forget_playlists(&self) {
        self.auth.forget("/me/tracks", &page_query(0, 1));
        self.forget_pages("/me/playlists", |o| page_query(o, PAGE));
        self.library_changed.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn forget_pages(&self, path: &str, query: impl Fn(u32) -> Vec<(&'static str, String)>) {
        let mut offset = 0;
        while self.auth.forget(path, &query(offset)) {
            offset += PAGE;
        }
    }

    fn kept(&self) -> LikedSongs {
        self.auth.cached_json(LIKED_SONGS, &[], Fresh::For(Duration::MAX)).unwrap_or_default()
    }

    fn keep(&self, songs: &LikedSongs) {
        if let Ok(json) = serde_json::to_value(songs) {
            self.auth.store(LIKED_SONGS, &[], Fresh::For(Duration::MAX), &json);
        }
    }

    /// The kept list, if it matches Liked Songs as last read or edited, so an
    /// edit made here can be made to it too.
    fn current_kept(&self) -> Option<LikedSongs> {
        let tag = self.liked.lock().ok()?.as_ref()?.tag();
        Some(self.kept()).filter(|kept| kept.tag() == tag)
    }

    /// Liked Songs from `offset`: all the rest of it once that's known, else
    /// the stored pages or one more. At most one call.
    async fn liked_tracks(&self, offset: u32, limit: u32) -> PortResult<Page<Track>> {
        let tag = self.list_tag(LIKED_URI).await;
        let kept = self.kept();
        if tag.as_deref() == Some(kept.tag().as_str()) {
            return Ok(rest_of(kept, offset));
        }
        let query = |o: u32| page_query(o, limit);
        let (items, total) = liked_rows(self.auth.get_json("/me/tracks", &query(offset), list_fresh(&tag)).await?);
        let stored = |o: usize| self.auth.cached_json("/me/tracks", &query(o as u32), list_fresh(&tag)).map(liked_rows);
        let Some(top) = assemble_pages(stored(0), |have| stored(have.len())) else {
            return Ok(available(Page { items, offset, total, skipped: 0 }));
        };
        let whole = || (top.items.len() >= total as usize).then(|| LikedSongs::from(top.items.clone()));
        if let Some(all) = kept.completed(&top.items, total as usize).or_else(whole) {
            self.keep(&all);
            return Ok(rest_of(all, offset));
        }
        Ok(available(if offset == 0 { top } else { Page { items, offset, total, skipped: 0 } }))
    }

    /// Liked Songs' whole length: what's kept, after reading from the top only
    /// until the rest is known. Pages after the first go slowly.
    async fn liked_length(&self) -> PortResult<LengthPage> {
        let tag = self.list_tag(LIKED_URI).await;
        let kept = self.kept();
        let whole = |all: &LikedSongs| LengthPage { total: all.count(), fetched: all.count(), length: all.total() };
        if tag.as_deref() == Some(kept.tag().as_str()) {
            return Ok(whole(&kept));
        }
        let mut read: Vec<Option<Track>> = Vec::new();
        loop {
            let query = page_query(read.len() as u32, PAGE);
            let page = self.auth.get_json::<Listing<SavedTrack>>("/me/tracks", &query, list_fresh(&tag));
            let page = if read.is_empty() { page.await? } else { BACKGROUND.scope(Some(UPDATE), page).await? };
            let (total, got) = (page.total, page.items.len() as u32);
            if total > LENGTH_MAX_TRACKS {
                return Ok(LengthPage { total, fetched: got, length: Duration::ZERO });
            }
            read.extend(liked_rows(page).0);
            let all = kept.completed(&read, total as usize);
            let all = all.or_else(|| (got == 0 || read.len() >= total as usize).then(|| read.clone().into()));
            if let Some(all) = all {
                self.keep(&all);
                return Ok(whole(&all));
            }
        }
    }

    async fn liked_row(&self, fresh: Fresh<'_>) -> PortResult<Playlist> {
        let liked = Liked::read(self.auth.get_json("/me/tracks", &page_query(0, 1), fresh).await?);
        Ok(self.keep_liked(liked))
    }

    /// Liked Songs' row, as just read.
    fn keep_liked(&self, liked: Liked) -> Playlist {
        let (track_count, version) = (liked.total, Some(liked.tag()));
        if let Ok(mut known) = self.liked.lock() {
            *known = Some(liked);
        }
        Playlist { uri: LIKED_URI.into(), name: "Liked Songs".into(), track_count, owned: true, version }
    }

    /// One page of the user's playlists: those that can open, then how many
    /// Spotify sent and has.
    async fn playlist_rows(
        &self,
        me: &str,
        offset: u32,
        limit: u32,
        fresh: Fresh<'_>,
    ) -> PortResult<(Vec<Playlist>, u32, u32)> {
        let page: Listing<WirePlaylist> =
            self.auth.get_json("/me/playlists", &page_query(offset, limit), fresh).await?;
        let got = page.items.len() as u32;
        if let Ok(mut snaps) = self.snapshots.lock() {
            for p in page.items.iter().flatten() {
                if let Some(s) = &p.snapshot_id {
                    snaps.insert(p.id.clone(), s.clone());
                }
            }
        }
        let mine = |p: &WirePlaylist| p.owner.id.as_deref() == Some(me);
        let rows = page.items.into_iter().flatten().filter(|p| p.collaborative || mine(p)).map(|p| Playlist {
            owned: mine(&p),
            uri: format!("spotify:playlist:{}", p.id),
            name: p.name,
            track_count: p.items.total.max(p.tracks.total),
            version: p.snapshot_id,
        });
        Ok((rows.collect(), got, page.total))
    }

    async fn me_id(&self) -> PortResult<&str> {
        self.me
            .get_or_try_init(|| async {
                let me: Me = self.auth.get_json("/me", &[], CATALOG).await?;
                Ok::<_, PortError>(me.id)
            })
            .await
            .map(String::as_str)
    }

    /// What a list's cached items are checked against: a playlist's
    /// `snapshot_id`, or Liked Songs' count and newest song. At startup Liked Songs
    /// can load before the playlist list, so they're read here if still unknown
    /// (from the same cached call the list makes).
    async fn list_tag(&self, uri: &str) -> Option<String> {
        if uri != LIKED_URI {
            return self.snapshots.lock().ok()?.get(id_of(uri)).cloned();
        }
        if let Some(liked) = self.liked.lock().ok()?.as_ref() {
            return Some(liked.tag());
        }
        let liked = Liked::read(self.auth.get_json("/me/tracks", &page_query(0, 1), LIBRARY).await.ok()?);
        let tag = liked.tag();
        *self.liked.lock().ok()? = Some(liked);
        Some(tag)
    }
}

#[async_trait]
impl SpotifyApi for LiveApi {
    async fn log_in(&self) -> PortResult<bool> {
        self.auth.log_in_again().await
    }

    /// Development-mode apps can open only playlists the user owns or
    /// collaborates on, so followed playlists are left out. Filtering breaks
    /// offset paging, so the whole (small) list is returned as one page.
    async fn playlists(&self, _offset: u32, limit: u32, again: bool) -> PortResult<Page<Playlist>> {
        let me = self.me_id().await?.to_string();
        let fresh = if self.library_changed.swap(false, std::sync::atomic::Ordering::Relaxed) || again {
            Fresh::Refetch
        } else {
            LIBRARY
        };
        // One cheap call so Liked Songs shows its count like the others.
        let mut items = vec![self.liked_row(fresh).await?];
        let mut api_offset = 0;
        loop {
            let (rows, got, total) = self.playlist_rows(&me, api_offset, limit, fresh).await?;
            items.extend(rows);
            api_offset += got;
            if got == 0 || api_offset >= total || api_offset >= PLAYLISTS_MAX {
                break;
            }
        }
        let total = items.len() as u32;
        Ok(Page { items, offset: 0, total, skipped: 0 })
    }

    async fn playlist_now(&self, uri: &Uri) -> PortResult<Option<Playlist>> {
        if uri == LIKED_URI {
            return self.liked_row(Fresh::Refetch).await.map(Some);
        }
        let me = self.me_id().await?.to_string();
        let mut offset = 0;
        loop {
            let (rows, got, total) = self.playlist_rows(&me, offset, PAGE, Fresh::Refetch).await?;
            if let Some(found) = rows.into_iter().find(|p| p.uri == *uri) {
                return Ok(Some(found));
            }
            offset += got;
            if got == 0 || offset >= total || offset >= PLAYLISTS_MAX {
                return Ok(None);
            }
        }
    }

    async fn liked_now(&self, changed: &[Uri]) -> PortResult<LikedNow> {
        let query = page_query(0, PAGE);
        let reply = self.auth.send_json(Method::GET, "/me/tracks", &query, None).await?;
        let page: Listing<SavedTrack> = parse(reply.clone())?;
        let liked = Liked::read(parse(reply.clone())?);
        self.auth.store("/me/tracks", &query, list_fresh(&Some(liked.tag())), &reply);
        // It has the count and the newest song too, so it serves the next start.
        self.auth.store("/me/tracks", &page_query(0, 1), LIBRARY, &reply);
        for uri in changed {
            self.auth.forget("/me/library/contains", &[("uris", uri.clone())]);
        }

        let total = page.total;
        let (items, _) = liked_rows(page);
        let all = self.kept().completed(&items, total as usize);
        let all = all.or_else(|| (items.len() >= total as usize).then(|| items.clone().into()));
        if let Some(all) = &all {
            self.keep(all);
        }
        Ok(LikedNow {
            row: self.keep_liked(liked),
            page: available(Page { items, offset: 0, total, skipped: 0 }),
            length: all.map(|all| all.total()),
        })
    }

    async fn artists(&self, after: Option<&Uri>, limit: u32) -> PortResult<Page<Artist>> {
        let query = |after: Option<&str>| {
            let mut q = vec![("type", "artist".to_string()), ("limit", limit.to_string())];
            q.extend(after.map(|id| ("after", id.to_string())));
            q
        };
        // A reopen gets every stored page at once, not one per scroll.
        if after.is_none() {
            let read = |after: Option<&str>| {
                self.auth.cached_json::<Followed>("/me/following", &query(after), FOLLOWED).map(to_artists)
            };
            let next = |have: &[Option<Artist>]| read(Some(id_of(&have.iter().rev().flatten().next()?.uri)));
            if let Some(page) = assemble_pages(read(None), next) {
                return Ok(available(page));
            }
        }
        let res: Followed = self.auth.get_json("/me/following", &query(after.map(|a| id_of(a))), FOLLOWED).await?;
        let (items, total) = to_artists(res);
        Ok(available(Page { items, offset: 0, total, skipped: 0 }))
    }

    async fn albums(&self, offset: u32, limit: u32) -> PortResult<Page<Album>> {
        if offset == 0 {
            let read = |offset: usize| {
                self.auth.cached_json("/me/albums", &page_query(offset as u32, limit), FOLLOWED).map(to_albums)
            };
            if let Some(page) = assemble_pages(read(0), |have| read(have.len())) {
                return Ok(available(page));
            }
        }
        let page = self.auth.get_json("/me/albums", &page_query(offset, limit), FOLLOWED).await?;
        let (items, total) = to_albums(page);
        Ok(available(Page { items, offset, total, skipped: 0 }))
    }

    async fn tracks(&self, context: &Uri, offset: u32, limit: u32) -> PortResult<Page<Track>> {
        if context == "spotui:search" {
            return Ok(Page { items: vec![], offset, total: 0, skipped: 0 });
        }
        // A reopen gets all that's kept at once (0 calls), so playing it
        // queues, and shuffles, the whole list.
        if context == LIKED_URI {
            return self.liked_tracks(offset, limit).await;
        }
        if let Some(id) = context.strip_prefix("spotify:album:") {
            let (album_path, tracks_path) = (format!("/albums/{id}"), format!("/albums/{id}/tracks"));
            let read = |album: &WireFullAlbum, p: Listing<WireTrack>| {
                let cover_url = smallest_cover(&album.images);
                let song = |t: WireTrack| Track {
                    album: album.name.clone(),
                    album_uri: Some(context.to_string()),
                    cover_url: cover_url.clone(),
                    ..to_track(t)
                };
                let items = p.items.into_iter().map(|t| t.map(song)).collect::<Vec<_>>();
                (items, p.total)
            };
            if offset == 0 {
                if let Some(mut album) = self.auth.cached_json::<WireFullAlbum>(&album_path, &[], CATALOG) {
                    let first = std::mem::take(&mut album.tracks);
                    let stored = |o: usize| {
                        self.auth
                            .cached_json(&tracks_path, &page_query(o as u32, limit), CATALOG)
                            .map(|p| read(&album, p))
                    };
                    if let Some(page) = assemble_pages(Some(read(&album, first)), |have| stored(have.len())) {
                        return Ok(available(page));
                    }
                }
            }
            let mut album: WireFullAlbum = self.auth.get_json(&album_path, &[], CATALOG).await?;
            let page = if offset == 0 {
                std::mem::take(&mut album.tracks)
            } else {
                self.auth.get_json(&tracks_path, &page_query(offset, limit), CATALOG).await?
            };
            let (items, total) = read(&album, page);
            return Ok(available(Page { items, offset, total, skipped: 0 }));
        }
        let path = format!("/playlists/{}/items", id_of(context));
        let read = playlist_songs;
        let tag = self.list_tag(context).await;
        if offset == 0 {
            let stored =
                |o: usize| self.auth.cached_json(&path, &tracks_query(o as u32, limit), list_fresh(&tag)).map(read);
            if let Some(page) = assemble_pages(stored(0), |have| stored(have.len())) {
                return Ok(available(page));
            }
        }
        // Development-mode apps may only read playlists the user owns or
        // collaborates on (403), and never Spotify's editorial ones (404).
        let page: Listing<PlaylistItem> =
            self.auth.get_json(&path, &tracks_query(offset, limit), list_fresh(&tag)).await.map_err(cant_open)?;
        let (items, total) = read(page);
        Ok(available(Page { items, offset, total, skipped: 0 }))
    }

    async fn tracks_again(&self, context: &Uri, offset: u32) -> PortResult<Page<Track>> {
        if !context.starts_with("spotify:playlist:") {
            return self.tracks(context, offset, PAGE).await; // the most Spotify sends of Liked Songs
        }
        let path = format!("/playlists/{}/items", id_of(context));
        let tag = self.list_tag(context).await;
        let stored = |o: usize| {
            let query = tracks_query(offset + o as u32, PAGE);
            self.auth.cached_json(&path, &query, list_fresh(&tag)).map(playlist_songs)
        };
        // Read before a limit or a quit cut it short, or by scrolling.
        if let Some(page) = assemble_from(offset, stored(0), |have| stored(have.len())) {
            return Ok(available(page));
        }
        // Twice what opening it reads, kept as the two pages that would.
        let query = tracks_query(offset, PAGE * 2);
        let reply = self.auth.send_json(Method::GET, &path, &query, None).await.map_err(cant_open)?;
        let (items, total) = playlist_songs(parse(reply.clone())?);
        for (at, page) in split_pages(&reply, offset) {
            self.auth.store(&path, &tracks_query(at, PAGE), list_fresh(&tag), &page);
        }
        Ok(available(Page { items, offset, total, skipped: 0 }))
    }

    async fn search(&self, query: &str, cat: SearchCategory, offset: u32) -> PortResult<SearchPage> {
        let type_ = match cat {
            SearchCategory::Songs => "track",
            SearchCategory::Artists => "artist",
            SearchCategory::Albums => "album",
        };
        let q = vec![
            ("q", query.to_string()),
            ("type", type_.to_string()),
            ("limit", SEARCH_PAGE.to_string()),
            ("offset", offset.to_string()),
        ];
        let res: serde_json::Value = self.auth.get_json("/search", &q, SEARCH).await?;
        let section = res.get(match cat {
            SearchCategory::Songs => "tracks",
            SearchCategory::Artists => "artists",
            SearchCategory::Albums => "albums",
        });
        let total = section.and_then(|v| v.get("total")).and_then(|n| n.as_u64()).unwrap_or(0);
        let total = (total as u32).min(SEARCH_MAX);
        let items = section.and_then(|v| v.get("items")).and_then(|v| v.as_array()).cloned().unwrap_or_default();

        let results = match cat {
            SearchCategory::Songs => {
                let tracks = items
                    .into_iter()
                    .filter_map(|v| serde_json::from_value::<WireTrack>(v).ok())
                    .map(to_track)
                    .collect();
                SearchResults::Tracks(tracks)
            }
            SearchCategory::Artists => {
                let artists = items
                    .into_iter()
                    .filter_map(|v| {
                        let name = v.get("name")?.as_str()?.to_string();
                        let id = v.get("id")?.as_str()?;
                        Some(Artist { uri: format!("spotify:artist:{id}"), name })
                    })
                    .collect();
                SearchResults::Artists(artists)
            }
            SearchCategory::Albums => {
                let albums = items
                    .into_iter()
                    .filter_map(|v| {
                        let name = v.get("name")?.as_str()?.to_string();
                        let id = v.get("id")?.as_str()?;
                        let artist = v
                            .get("artists")
                            .and_then(|a| a.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|x| x.get("name").and_then(|n| n.as_str()))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            })
                            .unwrap_or_default();
                        let track_count = v.get("total_tracks").and_then(|n| n.as_u64()).map(|n| n as u32);
                        Some(Album { uri: format!("spotify:album:{id}"), name, artist, cover_url: None, track_count })
                    })
                    .collect();
                SearchResults::Albums(albums)
            }
        };
        Ok(SearchPage { results, total })
    }

    async fn create_playlist(&self, name: &str) -> PortResult<Playlist> {
        let body = serde_json::json!({ "name": name, "public": false });
        let reply = self.auth.send_json(Method::POST, "/me/playlists", &[], Some(body)).await?;
        // Dropped from disk too: the next start must list it.
        self.forget_playlists();
        let made: WirePlaylist = parse(reply)?;
        if let (Some(snap), Ok(mut snaps)) = (made.snapshot_id.clone(), self.snapshots.lock()) {
            snaps.insert(made.id.clone(), snap);
        }
        Ok(Playlist {
            uri: format!("spotify:playlist:{}", made.id),
            name: name.into(),
            track_count: 0,
            owned: true,
            version: made.snapshot_id,
        })
    }

    async fn artist_releases(
        &self,
        artist: &Uri,
        group: Option<ReleaseKind>,
        offset: u32,
    ) -> PortResult<Page<Release>> {
        let path = format!("/artists/{}/albums", id_of(artist));
        // A reopen gets every stored page at once, not one per scroll.
        if offset == 0 {
            if let Some(page) = self.cached_releases(&path, group) {
                return Ok(page);
            }
        }
        let page: Listing<WireRelease> = self.auth.get_json(&path, &releases_query(group, offset), RELEASES).await?;
        let items = to_releases(page.items, group);
        Ok(Page { items, offset, total: page.total, skipped: 0 })
    }

    async fn cached_release_total(&self, artist: &Uri) -> Option<u32> {
        let path = format!("/artists/{}/albums", id_of(artist));
        let page: Total = self.auth.cached_json(&path, &releases_query(None, 0), RELEASES)?;
        Some(page.total)
    }

    async fn playlist_lengths(&self, playlist: &Uri, offset: u32) -> PortResult<LengthPage> {
        if playlist == LIKED_URI {
            return self.liked_length().await;
        }
        let tag = self.list_tag(playlist).await;
        let path = format!("/playlists/{}/items", id_of(playlist));
        let query = lengths_query(offset);
        let page = self.auth.get_json::<Listing<PlaylistItem>>(&path, &query, list_fresh(&tag));
        // A long one: the rest goes slowly, so it never crowds out the user.
        let page = if offset == 0 { page.await? } else { BACKGROUND.scope(Some(UPDATE), page).await? };
        let songs = page.items.iter().flatten().filter_map(|i| i.item.as_ref());
        let ms = songs.map(|t| t.duration_ms).sum::<u64>();
        let (total, fetched) = (page.total, page.items.len() as u32);
        Ok(LengthPage { total, fetched, length: Duration::from_millis(ms) })
    }

    async fn playlist_has(&self, playlist: &Uri, track: &Uri) -> PortResult<bool> {
        let path = format!("/playlists/{}/items", id_of(playlist));
        let tag = self.list_tag(playlist).await;
        let read = |p: Listing<PlaylistItem>| {
            (p.items.into_iter().map(|i| i.and_then(|i| i.item?.uri)).collect::<Vec<_>>(), p.total)
        };
        let holds = |uris: &[Option<String>]| uris.iter().any(|u| u.as_deref() == Some(track.as_str()));

        // The pages stored when it was opened.
        let stored = |o: usize| self.auth.cached_json(&path, &tracks_query(o as u32, PAGE), list_fresh(&tag)).map(read);
        if let Some(page) = assemble_pages(stored(0), |have| stored(have.len())) {
            if holds(&page.items) {
                return Ok(true);
            }
            if page.items.len() as u32 >= page.total {
                return Ok(false);
            }
        }
        // Those stored for its length, else read now.
        let mut offset = 0;
        loop {
            let page = read(self.auth.get_json(&path, &lengths_query(offset), list_fresh(&tag)).await?);
            let page = Page { items: page.0, offset, total: page.1, skipped: 0 };
            let got = page.items.len() as u32;
            if holds(&page.items) {
                return Ok(true);
            }
            offset += got;
            if got == 0 || offset >= page.total {
                return Ok(false);
            }
        }
    }

    async fn add_to_playlist(&self, playlist: &Uri, track: &Uri) -> PortResult<()> {
        let path = format!("/playlists/{}/items", id_of(playlist));
        let body = serde_json::json!({ "uris": [track] });
        let reply = self.auth.send_json(Method::POST, &path, &[], Some(body)).await?;
        self.playlist_edited(playlist, &reply);
        Ok(())
    }

    async fn remove_from_playlist(&self, playlist: &Uri, track: &Uri) -> PortResult<()> {
        let path = format!("/playlists/{}/items", id_of(playlist));
        let body = serde_json::json!({ "items": [{ "uri": track }] });
        let reply = self.auth.send_json(Method::DELETE, &path, &[], Some(body)).await?;
        self.playlist_edited(playlist, &reply);
        Ok(())
    }

    async fn save_to_library(&self, uri: &Uri) -> PortResult<()> {
        self.auth.send(Method::PUT, "/me/library", &[("uris", uri.clone())], None).await?;
        self.library_edited(uri, true);
        Ok(())
    }

    async fn like(&self, track: &Track) -> PortResult<()> {
        let kept = self.current_kept();
        self.save_to_library(&track.uri).await?;
        if let Some(mut kept) = kept {
            kept.liked(track.clone());
            self.keep(&kept);
        }
        Ok(())
    }

    async fn remove_from_library(&self, uri: &Uri) -> PortResult<()> {
        let kept = self.current_kept().filter(|_| uri.starts_with("spotify:track:"));
        self.auth.send(Method::DELETE, "/me/library", &[("uris", uri.clone())], None).await?;
        self.library_edited(uri, false);
        if let Some(mut kept) = kept {
            kept.unliked(uri);
            self.keep(&kept);
        }
        Ok(())
    }

    async fn in_library(&self, uri: &Uri) -> PortResult<bool> {
        let found: Vec<bool> = self.auth.get_json("/me/library/contains", &[("uris", uri.clone())], FOLLOWED).await?;
        Ok(found.first().copied().unwrap_or(false))
    }

    async fn cover(&self, url: &Uri) -> PortResult<Cover> {
        if let Some(cover) = self.auth.stored_cover(url).and_then(|bytes| decode_cover(&bytes)) {
            return Ok(Cover { from_disk: true, ..cover });
        }
        let bytes = self.auth.get_bytes(url).await?;
        let cover = decode_cover(&bytes).ok_or_else(|| PortError::Other("could not decode album art".into()))?;
        self.auth.store_cover(url, &bytes);
        Ok(cover)
    }
}
