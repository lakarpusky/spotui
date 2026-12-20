//! Static sample library used only by the `mock` feature for compile-checking
//! and offline UI iteration. Not compiled into the live build.

use std::time::Duration;

use crate::app::model::{Album, Artist, Playlist, Track};

pub const LIKED_URI: &str = "spotify:collection:liked";

fn track(uri: &str, title: &str, artist: &str, album: &str, secs: u64) -> Track {
    Track {
        uri: uri.into(),
        title: title.into(),
        artists: vec![artist.into()],
        artist_uri: Some("spotify:artist:kount".into()),
        album: album.into(),
        duration: Duration::from_secs(secs),
        cover_url: None,
    }
}

pub fn playlists() -> Vec<Playlist> {
    vec![
        Playlist { uri: LIKED_URI.into(), name: "Liked Songs".into(), track_count: 759, duration: None },
        Playlist { uri: "spotify:playlist:ncs".into(), name: "NCS Releases".into(), track_count: 300, duration: None },
        Playlist { uri: "spotify:playlist:edm".into(), name: "EDM Gaming Playlist".into(), track_count: 120, duration: None },
        Playlist { uri: "spotify:playlist:dj".into(), name: "DJ".into(), track_count: 0, duration: None },
    ]
}

pub fn artists() -> Vec<Artist> {
    ["Void Of Vision", "Beartooth", "Invent Animate", "Northlane", "Polaris", "Knocked Loose"]
        .iter()
        .map(|n| Artist { uri: format!("spotify:artist:{}", n.replace(' ', "")), name: (*n).into(), genres: vec!["metalcore".into()], discography: crate::app::model::Discography::Unknown })
        .collect()
}

pub fn albums() -> Vec<Album> {
    vec![
        Album { uri: "spotify:album:vignette".into(), name: "Vignette".into(), artist: "The Kount, Kaelin Ellis".into(), cover_url: None },
        Album { uri: "spotify:album:eclipse".into(), name: "Total Eclipse".into(), artist: "Black Moon".into(), cover_url: None },
    ]
}

pub fn tracks(_context: &str) -> Vec<Track> {
    vec![
        track("spotify:track:1", "Monarch", "IAMNOBODI", "Snapshots from Berlin", 128),
        track("spotify:track:2", "..FEISTY", "Fred again.., BIA", "..FEISTY", 172),
        track("spotify:track:3", "Space Bella Coola", "AAron EVO", "Space Bella Coola", 168),
        track("spotify:track:fools", "FOOLS", "The Kount, Kaelin Ellis", "Vignette", 79),
        track("spotify:track:5", "Looking Down the Barrel", "Black Moon, Sean Price", "Total Eclipse", 237),
        track("spotify:track:6", "Unbekannter Titel", "SSIO", "BB.U.M.SS.N.", 180),
        track("spotify:track:7", "Non Stop Pop Lock", "Dr. Evo, Dirty Birdy", "Non Stop Pop Lock", 191),
        track("spotify:track:8", "Boom Bye Yeah", "Sean Price", "Monkey Barz", 194),
    ]
}

