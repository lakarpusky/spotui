//! Live Web API adapter over reqwest. Parses only the fields spotui uses, so
//! Spotify's periodic field restrictions (e.g. `popularity`) never break it.
//! Read side is `LiveApi`; playback control is `LivePlayer`, targeting our
//! librespot device by id.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;

use crate::app::model::{
    Album, Artist, Cover, Discography, Playlist, SearchCategory, Track, Uri, LIKED_URI,
};

/// Album art is downscaled to this square size on decode; the UI renders it as
/// half-blocks, so a small grid is plenty and keeps memory/CPU trivial.
const COVER_SIDE: u32 = 64;
use crate::app::ports::{Page, PortError, PortResult, SearchPage, SpotifyApi};

/// Spotify rejects search offsets past 1000, so treat that as the end.
const SEARCH_MAX: u32 = 1000;
/// Development-mode apps get at most 10 search results per request.
const SEARCH_PAGE: u32 = 10;
/// How many search results to scan for an artist's tracks.
const ARTIST_TRACKS: u32 = 30;
/// Stop listing the user's playlists after this many (a safety cap).
const PLAYLISTS_MAX: u32 = 1000;
/// Above this many tracks a playlist's length isn't summed (too many calls).
const STATS_MAX: u32 = 2000;

use super::auth::WebAuth;

fn id_of(uri: &str) -> &str {
    uri.rsplit(':').next().unwrap_or(uri)
}

fn page_query(offset: u32, limit: u32) -> Vec<(&'static str, String)> {
    vec![("limit", limit.to_string()), ("offset", offset.to_string())]
}

// --- wire structs: only the fields we read ---

#[derive(Deserialize)]
struct Paging<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
    #[serde(default)]
    total: u32,
}

impl<T> Default for Paging<T> {
    fn default() -> Self {
        Self { items: Vec::new(), total: 0 }
    }
}

#[derive(Deserialize, Default)]
struct Named {
    #[serde(default)]
    name: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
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
}

#[derive(Deserialize, Default)]
struct WireTrackAlbum {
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
    let uri = t
        .uri
        .or_else(|| t.id.as_ref().map(|i| format!("spotify:track:{i}")))
        .unwrap_or_default();
    let (album, cover_url) = match t.album {
        Some(a) => (a.name, smallest_cover(&a.images)),
        None => (String::new(), None),
    };
    Track {
        uri,
        artist_uri: t.artists.first().and_then(|a| a.id.clone()).map(|i| format!("spotify:artist:{i}")),
        artists: t.artists.into_iter().map(|a| a.name).collect(),
        album,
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
    tracks: Paging<WireTrack>,
}

#[derive(Deserialize)]
struct Me {
    id: String,
}

#[derive(Deserialize)]
struct WireArtist {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct SearchTracks {
    #[serde(default)]
    tracks: Paging<WireTrack>,
}

#[derive(Deserialize)]
struct SavedTrack {
    track: WireTrack,
}
#[derive(Deserialize)]
struct PlaylistItem {
    /// Null when the item is unavailable. (The deprecated `track` twin is ignored.)
    #[serde(default)]
    item: Option<WireTrack>,
}

#[derive(Deserialize)]
struct Followed {
    artists: Paging<Named>,
}

/// Decode JPEG bytes and downscale to a square RGB grid for half-block render.
fn decode_cover(bytes: &[u8]) -> Option<Cover> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = image::imageops::resize(
        &img.to_rgb8(),
        COVER_SIDE,
        COVER_SIDE,
        image::imageops::FilterType::Triangle,
    );
    let pixels = small.pixels().map(|p| (p[0], p[1], p[2])).collect();
    Some(Cover { side: COVER_SIDE as u16, pixels })
}

pub struct LiveApi {
    auth: Arc<WebAuth>,
    /// The logged-in user's id, fetched once.
    me: tokio::sync::OnceCell<String>,
}

impl LiveApi {
    pub fn new(auth: Arc<WebAuth>) -> Self {
        Self { auth, me: tokio::sync::OnceCell::new() }
    }

    async fn me_id(&self) -> PortResult<&str> {
        self.me
            .get_or_try_init(|| async {
                let me: Me = self.auth.get_json("/me", &[]).await?;
                Ok::<_, PortError>(me.id)
            })
            .await
            .map(String::as_str)
    }

    /// Spotify removed "artist top tracks" for development-mode apps (Feb 2026).
    /// Stand in with the artist's most relevant tracks from search, keeping only
    /// tracks that credit this artist. Returned as one complete page.
    async fn artist_tracks(&self, id: &str) -> PortResult<Page<Track>> {
        let artist: WireArtist = self.auth.get_json(&format!("/artists/{id}"), &[]).await?;
        if artist.name.is_empty() {
            return Err(PortError::Other("artist not found".into()));
        }
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();
        for offset in (0..ARTIST_TRACKS).step_by(SEARCH_PAGE as usize) {
            let q = vec![
                ("q", format!("artist:\"{}\"", artist.name)),
                ("type", "track".to_string()),
                ("limit", SEARCH_PAGE.to_string()),
                ("offset", offset.to_string()),
            ];
            let res: SearchTracks = self.auth.get_json("/search", &q).await?;
            let got = res.tracks.items.len() as u32;
            items.extend(
                res.tracks
                    .items
                    .into_iter()
                    .filter(|t| t.artists.iter().any(|a| a.id.as_deref() == Some(id)))
                    .map(to_track)
                    .filter(|t| seen.insert(t.uri.clone())),
            );
            if got < SEARCH_PAGE {
                break;
            }
        }
        let total = items.len() as u32;
        Ok(Page { items, offset: 0, total })
    }
}

#[async_trait]
impl SpotifyApi for LiveApi {
    /// Development-mode apps can open only playlists the user owns or
    /// collaborates on, so followed playlists are left out. Filtering breaks
    /// offset paging, so the whole (small) list is returned as one page.
    async fn playlists(&self, _offset: u32, limit: u32) -> PortResult<Page<Playlist>> {
        let me = self.me_id().await?.to_string();
        let mut items = vec![Playlist { uri: LIKED_URI.into(), name: "Liked Songs".into(), track_count: 0, duration: None }];
        let mut api_offset = 0;
        loop {
            let page: Paging<WirePlaylist> = self.auth.get_json("/me/playlists", &page_query(api_offset, limit)).await?;
            let got = page.items.len() as u32;
            items.extend(
                page.items
                    .into_iter()
                    .filter(|p| p.collaborative || p.owner.id.as_deref() == Some(me.as_str()))
                    .map(|p| Playlist {
                        uri: format!("spotify:playlist:{}", p.id),
                        name: p.name,
                        track_count: p.items.total.max(p.tracks.total),
                        duration: None,
                    }),
            );
            api_offset += got;
            if got == 0 || api_offset >= page.total || api_offset >= PLAYLISTS_MAX {
                break;
            }
        }
        let total = items.len() as u32;
        Ok(Page { items, offset: 0, total })
    }

    async fn artists(&self, after: Option<&Uri>, limit: u32) -> PortResult<Page<Artist>> {
        let mut q = vec![("type", "artist".to_string()), ("limit", limit.to_string())];
        if let Some(after) = after {
            q.push(("after", id_of(after).to_string()));
        }
        let res: Followed = self.auth.get_json("/me/following", &q).await?;
        let total = res.artists.total;
        let items = res
            .artists
            .items
            .into_iter()
            .filter_map(|a| a.id.map(|id| Artist {
                uri: format!("spotify:artist:{id}"),
                name: a.name,
                genres: a.genres,
                discography: Discography::Unknown,
            }))
            .collect();
        Ok(Page { items, offset: 0, total })
    }

    async fn albums(&self, offset: u32, limit: u32) -> PortResult<Page<Album>> {
        let page: Paging<SavedAlbum> = self.auth.get_json("/me/albums", &page_query(offset, limit)).await?;
        let items = page
            .items
            .into_iter()
            .map(|s| Album {
                uri: format!("spotify:album:{}", s.album.id),
                name: s.album.name,
                artist: s.album.artists.into_iter().map(|a| a.name).collect::<Vec<_>>().join(", "),
                cover_url: smallest_cover(&s.album.images),
            })
            .collect();
        Ok(Page { items, offset, total: page.total })
    }

    async fn tracks(&self, context: &Uri, offset: u32, limit: u32) -> PortResult<Page<Track>> {
        if context == LIKED_URI || context == "spotui:search" {
            if context == LIKED_URI {
                let page: Paging<SavedTrack> = self.auth.get_json("/me/tracks", &page_query(offset, limit)).await?;
                let items = page.items.into_iter().map(|s| to_track(s.track)).collect();
                return Ok(Page { items, offset, total: page.total });
            }
            return Ok(Page { items: vec![], offset, total: 0 });
        }
        if let Some(id) = context.strip_prefix("spotify:artist:") {
            return self.artist_tracks(id).await;
        }
        if let Some(id) = context.strip_prefix("spotify:album:") {
            let album: WireFullAlbum = self.auth.get_json(&format!("/albums/{id}"), &[]).await?;
            let page = if offset == 0 {
                album.tracks
            } else {
                self.auth.get_json(&format!("/albums/{id}/tracks"), &page_query(offset, limit)).await?
            };
            let cover_url = smallest_cover(&album.images);
            let items = page
                .items
                .into_iter()
                .map(|t| Track { album: album.name.clone(), cover_url: cover_url.clone(), ..to_track(t) })
                .collect();
            return Ok(Page { items, offset, total: page.total });
        }
        let path = format!("/playlists/{}/items", id_of(context));
        let mut q = page_query(offset, limit);
        // Ask only for the fields we use — smaller payloads for large playlists.
        q.push(("fields", "total,items(item(uri,name,duration_ms,artists(name,id),album(name,images)))".to_string()));
        // Development-mode apps may only read playlists the user owns or
        // collaborates on (403), and never Spotify's editorial ones (404).
        let page: Paging<PlaylistItem> = self.auth.get_json(&path, &q).await.map_err(|e| match e {
            PortError::Http { status: 403, .. } => PortError::Other(
                "Spotify only lets this app open playlists you own or collaborate on.".into(),
            ),
            PortError::Http { status: 404, .. } => {
                PortError::Other("Spotify doesn't let this app open its own editorial playlists.".into())
            }
            e => e,
        })?;
        let items = page.items.into_iter().filter_map(|i| i.item).map(to_track).collect();
        Ok(Page { items, offset, total: page.total })
    }

    async fn search(&self, query: &str, cat: SearchCategory, offset: u32) -> PortResult<SearchPage> {
        use crate::app::model::SearchResults;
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
        let res: serde_json::Value = self.auth.get_json("/search", &q).await?;
        let section = res.get(match cat {
            SearchCategory::Songs => "tracks",
            SearchCategory::Artists => "artists",
            SearchCategory::Albums => "albums",
        });
        let total = section.and_then(|v| v.get("total")).and_then(|n| n.as_u64()).unwrap_or(0);
        let total = (total as u32).min(SEARCH_MAX);
        let items = section
            .and_then(|v| v.get("items"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let results = match cat {
            SearchCategory::Songs => {
                let tracks = items.into_iter().filter_map(|v| serde_json::from_value::<WireTrack>(v).ok()).map(to_track).collect();
                SearchResults::Tracks(tracks)
            }
            SearchCategory::Artists => {
                let artists = items.into_iter().filter_map(|v| {
                    let name = v.get("name")?.as_str()?.to_string();
                    let id = v.get("id")?.as_str()?;
                    let genres = v
                        .get("genres")
                        .and_then(|g| g.as_array())
                        .map(|g| g.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                        .unwrap_or_default();
                    Some(Artist { uri: format!("spotify:artist:{id}"), name, genres, discography: Discography::Unknown })
                }).collect();
                SearchResults::Artists(artists)
            }
            SearchCategory::Albums => {
                let albums = items.into_iter().filter_map(|v| {
                    let name = v.get("name")?.as_str()?.to_string();
                    let id = v.get("id")?.as_str()?;
                    let artist = v.get("artists").and_then(|a| a.as_array()).map(|arr| {
                        arr.iter().filter_map(|x| x.get("name").and_then(|n| n.as_str())).collect::<Vec<_>>().join(", ")
                    }).unwrap_or_default();
                    Some(Album { uri: format!("spotify:album:{id}"), name, artist, cover_url: None })
                }).collect();
                SearchResults::Albums(albums)
            }
        };
        Ok(SearchPage { results, total })
    }

    async fn create_playlist(&self, name: &str) -> PortResult<Playlist> {
        let body = serde_json::json!({ "name": name, "public": false });
        self.auth.send(Method::POST, "/me/playlists", &[], Some(body)).await?;
        Ok(Playlist { uri: String::new(), name: name.into(), track_count: 0, duration: None })
    }

    async fn artist_discography(&self, artist: &Uri) -> PortResult<(u32, u32)> {
        // Only `total` is needed, so ask for a single item per group.
        let path = format!("/artists/{}/albums", id_of(artist));
        let mut counts = [0u32; 2];
        for (count, group) in counts.iter_mut().zip(["album", "single"]) {
            let q = vec![("include_groups", group.to_string()), ("limit", "1".to_string())];
            let page: Paging<serde::de::IgnoredAny> = self.auth.get_json(&path, &q).await?;
            *count = page.total;
        }
        Ok((counts[0], counts[1]))
    }

    async fn playlist_stats(&self, playlist: &Uri) -> PortResult<(u32, Duration)> {
        let mut total_ms: u64 = 0;
        let mut offset = 0u32;
        loop {
            let (page_ms, got, total) = if playlist == LIKED_URI {
                let page: Paging<SavedTrack> = self.auth.get_json("/me/tracks", &page_query(offset, 50)).await?;
                let ms = page.items.iter().map(|s| s.track.duration_ms).sum::<u64>();
                (ms, page.items.len() as u32, page.total)
            } else {
                let path = format!("/playlists/{}/items", id_of(playlist));
                let mut q = page_query(offset, 100);
                q.push(("fields", "total,items(item(duration_ms))".to_string()));
                let page: Paging<PlaylistItem> = self.auth.get_json(&path, &q).await?;
                let ms = page.items.iter().filter_map(|i| i.item.as_ref()).map(|t| t.duration_ms).sum::<u64>();
                (ms, page.items.len() as u32, page.total)
            };
            // Very long lists: report the count, skip the (slow) length.
            if total > STATS_MAX {
                return Ok((total, Duration::ZERO));
            }
            total_ms += page_ms;
            offset += got;
            if got == 0 || offset >= total {
                return Ok((total, Duration::from_millis(total_ms)));
            }
        }
    }

    async fn add_to_playlist(&self, playlist: &Uri, track: &Uri) -> PortResult<()> {
        let path = format!("/playlists/{}/items", id_of(playlist));
        let body = serde_json::json!({ "uris": [track] });
        self.auth.send(Method::POST, &path, &[], Some(body)).await
    }

    async fn cover(&self, url: &Uri) -> PortResult<Cover> {
        let bytes = self.auth.get_bytes(url).await?;
        decode_cover(&bytes).ok_or_else(|| PortError::Other("could not decode album art".into()))
    }
}
