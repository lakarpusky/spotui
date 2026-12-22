//! Reads a whole list of added things, to find one by name. Each page comes
//! from disk while it's fresh, else from Spotify.

use std::future::Future;

use crate::app::lookup::{Added, Listed};
use crate::app::model::Artist;
use crate::app::ports::{Page, PortResult, SpotifyApi, PAGE};

pub async fn read_added(api: &dyn SpotifyApi, among: &Added) -> PortResult<Listed> {
    Ok(match among {
        Added::Albums => Listed::Albums(read_all(|have| api.albums(have.len() as u32, PAGE)).await?),
        Added::Artists => {
            let page = |have: &[Artist]| {
                let after = have.last().map(|a| a.uri.clone());
                async move { api.artists(after.as_ref(), PAGE).await }
            };
            Listed::Artists(read_all(page).await?)
        }
        Added::Songs(list) => {
            Listed::Songs(read_all(|have| api.tracks(&list.uri, have.len() as u32, PAGE)).await?)
        }
    })
}

/// Every page of a list; `next` gets what's read so far. All of it, since a
/// second match further on means the name alone can't tell which to remove.
pub(crate) async fn read_all<T, F>(mut next: impl FnMut(&[T]) -> F) -> PortResult<Vec<T>>
where
    F: Future<Output = PortResult<Page<T>>>,
{
    let mut all = Vec::new();
    loop {
        let page = next(&all).await?;
        let ended = page.items.is_empty();
        all.extend(page.items);
        if ended || all.len() as u32 >= page.total {
            return Ok(all);
        }
    }
}
