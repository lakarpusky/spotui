//! Spotify's replies, holding only the fields used, and how they read into the model.

use crate::app::model::{Album, Artist, Cover, Release, ReleaseKind, Track};
use crate::app::ports::Page;
use serde::de::{DeserializeOwned, Deserializer};
use serde::Deserialize;
use std::time::Duration;

/// Covers are downscaled to this on decode: half-blocks need no more.
pub(super) const COVER_SIDE: u32 = 64;

/// A page where one broken row doesn't take the rest with it: it's `None`, and
/// still counted, as Spotify's offsets do.
#[derive(Deserialize)]
#[serde(bound(deserialize = "T: DeserializeOwned"))]
pub(super) struct Listing<T> {
    #[serde(default, deserialize_with = "rows")]
    pub(super) items: Vec<Option<T>>,
    #[serde(default)]
    pub(super) total: u32,
}

impl<T> Default for Listing<T> {
    fn default() -> Self {
        Self { items: Vec::new(), total: 0 }
    }
}

/// Null, or without what it takes to open it, is `None`. With nothing on the
/// page readable the reply's shape has changed, which mustn't pass for empty.
pub(super) fn rows<'de, D: Deserializer<'de>, T: DeserializeOwned>(de: D) -> Result<Vec<Option<T>>, D::Error> {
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
pub(super) struct Named {
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) id: Option<String>,
}

#[derive(Deserialize, Default)]
pub(super) struct Total {
    #[serde(default)]
    pub(super) total: u32,
}

#[derive(Deserialize)]
pub(super) struct WireTrack {
    #[serde(default)]
    pub(super) uri: Option<String>,
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) duration_ms: u64,
    #[serde(default)]
    pub(super) artists: Vec<Named>,
    #[serde(default)]
    pub(super) album: Option<WireTrackAlbum>,
    /// Not in every reply (albums leave it out).
    #[serde(default)]
    pub(super) is_playable: Option<bool>,
}

#[derive(Deserialize, Default)]
pub(super) struct WireTrackAlbum {
    /// Local files have none.
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) images: Vec<WireImage>,
}

#[derive(Deserialize)]
pub(super) struct WireImage {
    #[serde(default)]
    pub(super) url: String,
}

/// Spotify returns images largest-first; the last is the smallest thumbnail.
pub(super) fn smallest_cover(images: &[WireImage]) -> Option<String> {
    images.last().map(|i| i.url.clone()).filter(|u| !u.is_empty())
}

pub(super) fn to_track(t: WireTrack) -> Track {
    let uri = t.uri.or_else(|| t.id.as_ref().map(|i| format!("spotify:track:{i}"))).unwrap_or_default();
    let (album, album_uri, cover_url) = match t.album {
        Some(a) => (a.name, a.id.map(|i| format!("spotify:album:{i}")), smallest_cover(&a.images)),
        None => (String::new(), None, None),
    };
    Track {
        // Local files and podcast episodes can't play here.
        playable: t.is_playable.unwrap_or(true) && uri.starts_with("spotify:track:"),
        uri: uri.into(),
        artist_uri: t.artists.first().and_then(|a| a.id.clone()).map(|i| format!("spotify:artist:{i}").into()),
        artists: t.artists.into_iter().map(|a| a.name).collect(),
        album,
        album_uri: album_uri.map(Into::into),
        cover_url: cover_url.map(Into::into),
        title: t.name,
        duration: Duration::from_millis(t.duration_ms),
    }
}

#[derive(Deserialize)]
pub(super) struct WirePlaylist {
    pub(super) id: String,
    #[serde(default)]
    pub(super) collaborative: bool,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) owner: Named,
    /// Changes whenever the playlist does; validates its cached items.
    #[serde(default)]
    pub(super) snapshot_id: Option<String>,
    /// Track count. Spotify renamed `tracks` to `items` (Feb 2026); read both.
    #[serde(default)]
    pub(super) items: Total,
    #[serde(default)]
    pub(super) tracks: Total,
}

#[derive(Deserialize)]
pub(super) struct SavedAlbum {
    pub(super) album: WireAlbum,
}

#[derive(Deserialize)]
pub(super) struct WireAlbum {
    pub(super) id: String,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) total_tracks: Option<u32>,
    #[serde(default)]
    pub(super) artists: Vec<Named>,
    #[serde(default)]
    pub(super) images: Vec<WireImage>,
}

/// `GET /albums/{id}`: the album's own name and art, plus its first page of
/// tracks (which, being simplified, carry no album object).
#[derive(Deserialize)]
pub(super) struct WireFullAlbum {
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) images: Vec<WireImage>,
    #[serde(default)]
    pub(super) tracks: Listing<WireTrack>,
}

#[derive(Deserialize)]
pub(super) struct Me {
    pub(super) id: String,
}

/// `album_group` is deprecated, so the kind comes from `album_type`.
#[derive(Deserialize)]
pub(super) struct WireRelease {
    pub(super) id: String,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) album_type: String,
    #[serde(default)]
    pub(super) release_date: String,
    #[serde(default)]
    pub(super) total_tracks: u32,
    #[serde(default)]
    pub(super) images: Vec<WireImage>,
}

pub(super) fn playlist_songs(p: Listing<PlaylistItem>) -> (Vec<Option<Track>>, u32) {
    (p.items.into_iter().map(|i| i.and_then(|i| i.item).map(to_track)).collect(), p.total)
}

pub(super) fn to_artists(res: Followed) -> (Vec<Option<Artist>>, u32) {
    let total = res.artists.total;
    let artist = |a: Named| a.id.map(|id| Artist { uri: format!("spotify:artist:{id}").into(), name: a.name });
    (res.artists.items.into_iter().map(|a| a.and_then(artist)).collect(), total)
}

pub(super) fn to_albums(page: Listing<SavedAlbum>) -> (Vec<Option<Album>>, u32) {
    let album = |s: SavedAlbum| Album {
        uri: format!("spotify:album:{}", s.album.id).into(),
        name: s.album.name,
        artist: s.album.artists.into_iter().map(|a| a.name).collect::<Vec<_>>().join(", "),
        cover_url: smallest_cover(&s.album.images).map(Into::into),
        track_count: s.album.total_tracks,
    };
    (page.items.into_iter().map(|s| s.map(album)).collect(), page.total)
}

/// A broken row keeps its place. It takes the kind of the group asked for, else
/// of the row before it, since Spotify lists group by group.
pub(super) fn to_releases(rows: Vec<Option<WireRelease>>, group: Option<ReleaseKind>) -> Vec<Release> {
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

pub(super) fn to_release(r: WireRelease) -> Release {
    let kind = match r.album_type.as_str() {
        "single" => ReleaseKind::Single,
        "compilation" => ReleaseKind::Compilation,
        _ => ReleaseKind::Album,
    };
    Release {
        uri: format!("spotify:album:{}", r.id).into(),
        name: r.name,
        kind,
        year: r.release_date.get(..4).and_then(|y| y.parse().ok()),
        track_count: r.total_tracks,
        cover_url: smallest_cover(&r.images),
    }
}

#[derive(Deserialize)]
pub(super) struct SavedTrack {
    /// Null when the song is unavailable.
    #[serde(default)]
    pub(super) track: Option<WireTrack>,
}

#[derive(Deserialize)]
pub(super) struct PlaylistItem {
    /// Null when the item is unavailable. (The deprecated `track` twin is ignored.)
    #[serde(default)]
    pub(super) item: Option<WireTrack>,
}

#[derive(Deserialize)]
pub(super) struct Followed {
    pub(super) artists: Listing<Named>,
}

/// Rows as a page, the unavailable and unreadable ones left out but counted.
pub(super) fn available<T>(rows: Page<Option<T>>) -> Page<T> {
    let count = rows.items.len();
    let items: Vec<T> = rows.items.into_iter().flatten().collect();
    Page { skipped: (count - items.len()) as u32, items, offset: rows.offset, total: rows.total }
}

pub(super) fn decode_cover(bytes: &[u8]) -> Option<Cover> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = image::imageops::resize(&img.to_rgb8(), COVER_SIDE, COVER_SIDE, image::imageops::FilterType::Triangle);
    let pixels = small.pixels().map(|p| (p[0], p[1], p[2])).collect();
    Some(Cover { side: COVER_SIDE as u16, pixels, from_disk: false })
}

pub(super) fn liked_rows(p: Listing<SavedTrack>) -> (Vec<Option<Track>>, u32) {
    (p.items.into_iter().map(|s| s.and_then(|s| s.track).map(to_track)).collect(), p.total)
}
