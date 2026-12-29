//! The search overlay.

use crate::app::app::fail;
use crate::app::model::{Loadable, SearchCategory};
use crate::app::nav::Overlay;
use crate::app::open::searching;
use crate::app::ports::SearchPage;
use crate::app::store::Search;
use crate::app::sync::search_terms;
use crate::app::{model, sync, App, Effect};
use std::time::{Duration, Instant};

/// Search pages are only 10 long, so page in a little before the end.
pub(in crate::app) const SEARCH_MARGIN: usize = 3;

/// Spotify refuses a longer query.
pub(in crate::app) const QUERY_MAX: usize = 250;

/// Typing pause after which the query is sent.
pub(in crate::app) const SEARCH_IDLE: Duration = Duration::from_millis(300);

/// The search box's query, once typing has paused.
pub(in crate::app) fn due_search(state: &mut App) -> Vec<Effect> {
    if !state.sync.search_is_due() {
        return vec![];
    }
    send_search(state)
}

/// Send the pending query now.
pub(in crate::app) fn send_search(state: &mut App) -> Vec<Effect> {
    state.sync.search_due = None;
    clear_search_results(state);
    match &state.nav.overlay {
        Overlay::Search { query, category, .. } => sync::first_search(&mut state.store, query, *category),
        _ => vec![],
    }
}

pub(in crate::app) fn open_search(state: &mut App) -> Vec<Effect> {
    state.nav.overlay = Overlay::Search { query: String::new(), category: model::SearchCategory::Songs, selected: 0 };
    state.store.search = Default::default();
    vec![]
}

pub(in crate::app) fn type_query(state: &mut App, c: char) -> Vec<Effect> {
    match &state.nav.overlay {
        Overlay::Search { query, .. } if query.chars().count() >= QUERY_MAX => {
            fail(state, &format!("A search can be {QUERY_MAX} characters at most."))
        }
        _ => search_edit(state, |q| q.push(c)),
    }
}

pub(in crate::app) fn set_category(state: &mut App, cat: SearchCategory) -> Vec<Effect> {
    if let Overlay::Search { category, query, .. } = &mut state.nav.overlay {
        *category = cat;
        let due = search_terms(query).len() >= 2;
        clear_search_results(state);
        if due {
            state.sync.search_due = Some(Instant::now() + SEARCH_IDLE);
        }
    }
    vec![]
}

/// Closes the search or the `:` line.
pub(in crate::app) fn close_overlay(state: &mut App) -> Vec<Effect> {
    state.sync.search_due = None;
    // A search error belongs to the search; don't carry it back to the list.
    if searching(state) && matches!(state.store.search.results, Loadable::Failed) {
        state.last_error = None;
    }
    state.nav.overlay = Overlay::None;
    state.nav.confirm = None;
    vec![]
}

pub(in crate::app) fn search_loaded(
    state: &mut App,
    q: String,
    cat: SearchCategory,
    offset: u32,
    page: SearchPage,
) -> Vec<Effect> {
    if let Overlay::Search { category, query, selected } = &mut state.nav.overlay {
        let Search { results, total, fetched, loading_more } = &mut state.store.search;
        // Drop replies for an older query or another category.
        if *category != cat || search_terms(query) != q {
            return vec![];
        }
        let raw = page.results.len() as u32;
        *total = page.total;
        *fetched = offset + raw;
        *loading_more = false;
        match results {
            Loadable::Loaded(loaded) if offset > 0 => loaded.extend_unique(page.results),
            _ => {
                *results = Loadable::Loaded(page.results.deduped());
                *selected = 0;
            }
        }
        // Repeats can leave the list short; keep paging so the cursor
        // isn't left waiting at the end.
        if let Loadable::Loaded(loaded) = results {
            if raw > 0 && *fetched < *total && *selected + SEARCH_MARGIN >= loaded.len() {
                return sync::search_page(&mut state.store, query, cat);
            }
        }
    }
    vec![]
}

pub(in crate::app) fn search_edit(state: &mut App, f: impl FnOnce(&mut String)) -> Vec<Effect> {
    if let Overlay::Search { query, .. } = &mut state.nav.overlay {
        let before = search_terms(query);
        f(query);
        let terms = search_terms(query);
        // Spacing alone isn't a new query: keep its results (or its pending send).
        if terms == before {
            return vec![];
        }
        let due = terms.len() >= 2;
        clear_search_results(state);
        state.sync.search_due = due.then(|| Instant::now() + SEARCH_IDLE);
    }
    vec![]
}

/// A new query (or category) is its own call: nothing of the last one stays.
pub(in crate::app) fn clear_search_results(state: &mut App) {
    if let Overlay::Search { selected, .. } = &mut state.nav.overlay {
        *selected = 0;
        state.store.search = Default::default();
    }
}
