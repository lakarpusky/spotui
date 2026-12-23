//! The search overlay's query.

use super::*;

pub(super) fn search_edit(state: &mut AppState, f: impl FnOnce(&mut String)) -> Vec<Effect> {
    if let Overlay::Search { query, .. } = &mut state.overlay {
        let before = search_terms(query);
        f(query);
        let terms = search_terms(query);
        // Spacing alone isn't a new query: keep its results (or its pending send).
        if terms == before {
            return vec![];
        }
        let due = terms.len() >= 2;
        clear_search_results(state);
        state.search_due = due.then(|| Instant::now() + SEARCH_IDLE);
    }
    vec![]
}

/// A new query (or category) is its own call: nothing of the last one stays.
pub(super) fn clear_search_results(state: &mut AppState) {
    if let Overlay::Search { results, selected, total, fetched, loading_more, .. } = &mut state.overlay {
        *selected = 0;
        *total = 0;
        *fetched = 0;
        *loading_more = false;
        *results = Loadable::NotLoaded;
    }
}

/// The search box's query, once typing has paused (`search_due` has passed).
pub(super) fn due_search(state: &mut AppState) -> Vec<Effect> {
    if state.search_due.is_none_or(|due| Instant::now() < due) {
        return vec![];
    }
    send_search(state)
}

/// Send the pending query now: the results show as loading only from here.
pub(super) fn send_search(state: &mut AppState) -> Vec<Effect> {
    state.search_due = None;
    clear_search_results(state);
    match &mut state.overlay {
        Overlay::Search { query, category, results, .. } if search_terms(query).len() >= 2 => {
            *results = Loadable::Loading;
            vec![Effect::Search { query: search_terms(query), cat: *category, offset: 0 }]
        }
        _ => vec![],
    }
}

/// The query as Spotify gets it: words split by single spaces, so spacing
/// alone never makes a new query (or a new cache key).
pub(super) fn search_terms(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ")
}
