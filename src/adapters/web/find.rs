//! Reads a whole list of added things, to find one by name. Each page comes
//! from disk while it's fresh, else from Spotify.

use std::future::Future;

use crate::app::commands::lookup::{Added, Listed};
use crate::app::model::Artist;
use crate::app::ports::{Page, PortResult, SpotifyApi, PAGE};

pub async fn read_added(api: &dyn SpotifyApi, among: &Added) -> PortResult<Listed> {
    Ok(match among {
        Added::Albums => Listed::Albums(read_all(|_, offset| api.albums(offset, PAGE)).await?),
        Added::Artists => {
            let page = |have: &[Artist], _| {
                let after = have.last().map(|a| a.uri.clone());
                async move { api.artists(after.as_ref(), PAGE).await }
            };
            Listed::Artists(read_all(page).await?)
        }
        Added::Songs(list) => Listed::Songs(read_all(|_, offset| api.tracks(&list.uri, offset, PAGE)).await?),
    })
}

/// Every page of a list; `next` gets what's read so far and the next offset. All of it, since a
/// second match further on means the name alone can't tell which to remove.
pub(crate) async fn read_all<T, F>(mut next: impl FnMut(&[T], u32) -> F) -> PortResult<Vec<T>>
where
    F: Future<Output = PortResult<Page<T>>>,
{
    let mut all = Vec::new();
    let mut offset = 0;
    loop {
        let page = next(&all, offset).await?;
        let rows = page.items.len() as u32 + page.skipped;
        offset += rows;
        all.extend(page.items);
        if rows == 0 || offset >= page.total {
            return Ok(all);
        }
    }
}
