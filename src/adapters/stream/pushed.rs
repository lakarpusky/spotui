//! What Spotify pushes over the streaming connection when the library changes
//! elsewhere. Undocumented protobuf: read as an empty message, every field is
//! kept as an unknown one.

use librespot::core::spotify_id::SpotifyId;
use protobuf::well_known_types::empty::Empty;
use protobuf::{Message, UnknownValueRef};

use crate::app::model::Uri;

/// The songs in a collection push: each item (field 1) holds its kind (field 1,
/// 0 for a song) and its id (field 2). Anything else in it is skipped.
pub fn songs(payload: &[u8]) -> Vec<Uri> {
    let Ok(push) = Empty::parse_from_bytes(payload) else { return vec![] };
    push.unknown_fields()
        .iter()
        .filter_map(|field| match field {
            (1, UnknownValueRef::LengthDelimited(item)) => song(item),
            _ => None,
        })
        .collect()
}

fn song(item: &[u8]) -> Option<Uri> {
    let item = Empty::parse_from_bytes(item).ok()?;
    let (mut kind, mut id) = (0, None);
    for field in item.unknown_fields().iter() {
        match field {
            (1, UnknownValueRef::Varint(k)) => kind = k,
            (2, UnknownValueRef::LengthDelimited(raw)) => id = SpotifyId::from_raw(raw).ok(),
            _ => {}
        }
    }
    if kind != 0 {
        return None;
    }
    Some(format!("spotify:track:{}", id?.to_base62().ok()?).into())
}
