use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::app::model::Uri;

/// Values that cost extra API calls to work out, with when each was fetched.
/// A stale value still shows until the background refreshes it.
pub struct Timed<V> {
    map: HashMap<Uri, (V, Instant)>,
    ttl: Duration,
}

impl<V> Timed<V> {
    pub fn new(ttl: Duration) -> Self {
        Self { map: HashMap::new(), ttl }
    }

    pub fn get(&self, uri: &str) -> Option<&V> {
        self.map.get(uri).map(|(v, _)| v)
    }

    pub fn is_fresh(&self, uri: &str) -> bool {
        self.map.get(uri).is_some_and(|(_, at)| at.elapsed() < self.ttl)
    }

    pub fn remove(&mut self, uri: &str) {
        self.map.remove(uri);
    }

    pub fn put(&mut self, uri: &str, value: V) {
        self.map.insert(uri.to_string(), (value, Instant::now()));
    }

    #[cfg(test)]
    pub fn age(&mut self, uri: &str, by: Duration) {
        if let Some((_, at)) = self.map.get_mut(uri) {
            *at -= by;
        }
    }
}
