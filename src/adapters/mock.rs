//! In-memory adapters for the `mock` feature. Let the full core, runtime, and
//! UI compile and run without network, OAuth, or audio libraries — used for
//! development and CI only. The live build never pulls these in.
//!
//! Playback state is owned by the reducer (as in the live build), so the mock
//! player is a no-op: it exists only so the UI has something to drive.

use async_trait::async_trait;

use crate::app::model::{Album, Artist, Cover, Playlist, ReleaseGroup, SearchCategory, Track, Uri};
use crate::app::ports::{LengthPage, Page, Player, PortResult, SearchPage, SpotifyApi};

use super::sample;

pub struct MockApi;

fn page<T>(items: Vec<T>) -> Page<T> {
    let total = items.len() as u32;
    Page { items, offset: 0, total }
}

#[async_trait]
impl SpotifyApi for MockApi {
    async fn playlists(&self, _o: u32, _l: u32) -> PortResult<Page<Playlist>> {
        Ok(page(sample::playlists()))
    }
    async fn artists(&self, _after: Option<&Uri>, _l: u32) -> PortResult<Page<Artist>> {
        Ok(page(sample::artists()))
    }
    async fn albums(&self, _o: u32, _l: u32) -> PortResult<Page<Album>> {
        Ok(page(sample::albums()))
    }
    async fn tracks(&self, context: &Uri, _o: u32, _l: u32) -> PortResult<Page<Track>> {
        Ok(page(sample::tracks(context)))
    }
    async fn search(&self, query: &str, cat: SearchCategory, offset: u32) -> PortResult<SearchPage> {
        use crate::app::model::SearchResults;
        let q = query.to_lowercase();
        let matches: Vec<Track> = sample::tracks(sample::LIKED_URI)
            .into_iter()
            .filter(|t| t.title.to_lowercase().contains(&q) || t.artist_line().to_lowercase().contains(&q))
            .collect();
        Ok(match cat {
            SearchCategory::Songs => SearchPage {
                total: matches.len() as u32,
                results: SearchResults::Tracks(matches.into_iter().skip(offset as usize).take(10).collect()),
            },
            SearchCategory::Artists => SearchPage { results: SearchResults::Artists(vec![]), total: 0 },
            SearchCategory::Albums => SearchPage { results: SearchResults::Albums(vec![]), total: 0 },
        })
    }
    async fn create_playlist(&self, name: &str) -> PortResult<Playlist> {
        Ok(Playlist { uri: format!("spotify:playlist:{name}"), name: name.into(), track_count: 0 })
    }
    async fn release_count(&self, _artist: &Uri, group: ReleaseGroup) -> PortResult<u32> {
        Ok(match group {
            ReleaseGroup::Albums => 3,
            ReleaseGroup::Singles => 2,
        })
    }
    async fn playlist_lengths(&self, playlist: &Uri, offset: u32) -> PortResult<LengthPage> {
        let tracks = sample::tracks(playlist);
        let page: Vec<_> = tracks.iter().skip(offset as usize).take(100).collect();
        Ok(LengthPage {
            total: tracks.len() as u32,
            fetched: page.len() as u32,
            length: page.iter().map(|t| t.duration).sum(),
        })
    }
    async fn add_to_playlist(&self, _p: &Uri, _t: &Uri) -> PortResult<()> {
        Ok(())
    }
    async fn cover(&self, _url: &Uri) -> PortResult<Cover> {
        let side: u16 = 64;
        let pixels = (0..side as u32 * side as u32)
            .map(|i| {
                let (x, y) = ((i % side as u32) as u8, (i / side as u32) as u8);
                (x.wrapping_mul(4), y.wrapping_mul(4), 0x43)
            })
            .collect();
        Ok(Cover { side, pixels })
    }
}

pub struct MockPlayer;

#[async_trait]
impl Player for MockPlayer {
    async fn play(&self, _context: &Uri, _track: &Uri) -> PortResult<()> {
        Ok(())
    }
    async fn pause(&self) -> PortResult<()> {
        Ok(())
    }
    async fn resume(&self) -> PortResult<()> {
        Ok(())
    }
    async fn seek(&self, _position_ms: u32) -> PortResult<()> {
        Ok(())
    }
    async fn set_volume(&self, _volume: u8) -> PortResult<()> {
        Ok(())
    }
}
