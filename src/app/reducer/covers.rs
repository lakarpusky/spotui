use crate::app::nav::Screen;
use crate::app::reducer::{COVER_BATCH, COVER_PAUSE, COVER_WANTED};
use crate::app::{AppState, Effect};
use std::time::Instant;

pub(in crate::app) fn want_cover(state: &AppState, url: Option<&str>) -> Option<Effect> {
    let url = url?;
    if url.is_empty() || state.store.covers.contains(url) {
        return None;
    }
    Some(Effect::FetchCover { url: url.to_string() })
}

pub(in crate::app) fn batch_reply(state: &mut AppState, url: &str, downloaded: bool) {
    if state.cover_batch.remove(url) && downloaded {
        state.cover_due = Some(Instant::now() + COVER_PAUSE);
    }
}

/// The next few missing covers of the artist page on screen, nearest the cursor
/// first (image CDN, not the Web API). One batch at a time.
pub(in crate::app) fn next_covers(state: &mut AppState) -> Vec<Effect> {
    if !state.cover_batch.is_empty() || state.cover_due.is_some_and(|due| Instant::now() < due) {
        return vec![];
    }
    let Screen::Artist(page) = &state.nav.screen else { return vec![] };
    let page = page.with(state.store.discography(&page.uri));
    let Some(list) = page.shown() else { return vec![] };
    let cards = page.choices();
    let mut near: Vec<usize> = (0..cards.len()).collect();
    near.sort_by_key(|&i| i.abs_diff(page.selected));
    let mut batch = Vec::new();
    for i in near.into_iter().take(COVER_WANTED) {
        let Some(url) = list.items[cards[i]].cover_url.as_deref() else { continue };
        if state.cover_asks.contains_key(url) || batch.iter().any(|b| b == url) {
            continue;
        }
        if want_cover(state, Some(url)).is_some() {
            batch.push(url.to_string());
            if batch.len() == COVER_BATCH {
                break;
            }
        }
    }
    state.cover_batch = batch.iter().cloned().collect();
    batch.into_iter().map(|url| Effect::FetchCover { url }).collect()
}
