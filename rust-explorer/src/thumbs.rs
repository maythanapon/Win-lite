//! Decides which thumbnail loads next.
//!
//! Loading one can take a second (cloud photos fetch theirs from the network), so only what is
//! on screen, and then the screen below it, may wait in line. Every paint asks for all of
//! those; whatever the latest paint did not ask for has been scrolled past and is dropped.

use crate::preview::BoundedLruCache;
use std::collections::{HashMap, HashSet};

struct Queued<J> {
    /// Not on screen yet: loads only when nothing visible is waiting.
    ahead: bool,
    order: u64,
    job: J,
}

pub struct ThumbStore<J, V> {
    min_capacity: usize,
    cache: BoundedLruCache<String, V>,
    queue: HashMap<String, Queued<J>>,
    loading: HashSet<String>,
    /// Everything the current paint has asked for, loaded or not.
    asked: HashSet<String>,
    next_order: u64,
}

impl<J, V> ThumbStore<J, V> {
    pub fn new(min_capacity: usize) -> Self {
        Self {
            min_capacity,
            cache: BoundedLruCache::new(min_capacity),
            queue: HashMap::new(),
            loading: HashSet::new(),
            asked: HashSet::new(),
            next_order: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.cache.capacity()
    }

    pub fn has_jobs(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn begin_frame(&mut self) {
        self.asked.clear();
    }

    /// Returns the thumbnail, or queues it and returns `None`.
    pub fn get_or_queue(&mut self, key: &str, job: impl FnOnce() -> J) -> Option<&V> {
        if !self.asked.contains(key) {
            self.asked.insert(key.to_string());
        }
        if self.cache.contains_key(key) {
            return self.cache.get(key);
        }
        self.enqueue(key, false, job);
        None
    }

    /// Queues a thumbnail that is about to scroll into view.
    pub fn prefetch(&mut self, key: &str, job: impl FnOnce() -> J) {
        if self.asked.insert(key.to_string()) && !self.cache.contains_key(key) {
            self.enqueue(key, true, job);
        }
    }

    fn enqueue(&mut self, key: &str, ahead: bool, job: impl FnOnce() -> J) {
        if self.loading.contains(key) {
            return;
        }
        let order = self.next_order;
        self.next_order += 1;
        match self.queue.get_mut(key) {
            Some(queued) => (queued.ahead, queued.order) = (ahead, order),
            None => {
                self.queue.insert(key.to_string(), Queued { ahead, order, job: job() });
            }
        }
    }

    /// Drops what is no longer asked for, and keeps room for twice what is. With less room than
    /// one screen, each thumbnail would push out another that has to load again.
    pub fn end_frame(&mut self) {
        let asked = &self.asked;
        self.queue.retain(|key, _| asked.contains(key));
        self.cache.set_capacity(self.min_capacity.max(asked.len() * 2));
    }

    /// The next thumbnail to load, topmost first. Call `finish` with the result.
    pub fn next_job(&mut self) -> Option<(String, J)> {
        let key = self
            .queue
            .iter()
            .min_by_key(|(key, queued)| (!self.asked.contains(*key), queued.ahead, queued.order))
            .map(|(key, _)| key.clone())?;
        let queued = self.queue.remove(&key)?;
        self.loading.insert(key.clone());
        Some((key, queued.job))
    }

    pub fn finish(&mut self, key: String, value: V) {
        self.loading.remove(&key);
        self.cache.insert(key, value);
    }

    /// Forgets everything except which thumbnails are being loaded right now.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.queue.clear();
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn paint(store: &mut ThumbStore<(), i32>, keys: &[&str]) {
        store.begin_frame();
        for key in keys {
            store.get_or_queue(key, || ());
        }
        store.end_frame();
    }

    fn drain(store: &mut ThumbStore<(), i32>) -> Vec<String> {
        std::iter::from_fn(|| store.next_job().map(|(key, _)| key)).collect()
    }

    #[test]
    fn loads_what_is_on_screen_from_the_top() {
        let mut store = ThumbStore::new(64);
        paint(&mut store, &["a", "b", "c"]);
        assert_eq!(drain(&mut store), ["a", "b", "c"]);
    }

    #[test]
    fn forgets_thumbnails_that_were_scrolled_past() {
        let mut store = ThumbStore::new(64);
        paint(&mut store, &["a", "b", "c"]);
        paint(&mut store, &["c", "d"]);
        assert_eq!(drain(&mut store), ["c", "d"]);

        // Scrolling back asks for them again.
        paint(&mut store, &["a"]);
        assert_eq!(drain(&mut store), ["a"]);
    }

    #[test]
    fn the_next_screen_waits_for_this_one() {
        let mut store = ThumbStore::new(64);
        store.begin_frame();
        store.prefetch("next", || ());
        store.get_or_queue("shown", || ());
        store.end_frame();
        assert_eq!(drain(&mut store), ["shown", "next"]);

        // Scrolling there makes it as urgent as the rest, in screen order.
        let mut store = ThumbStore::new(64);
        store.begin_frame();
        store.prefetch("a", || ());
        store.end_frame();
        paint(&mut store, &["a", "b"]);
        assert_eq!(drain(&mut store), ["a", "b"]);
    }

    #[test]
    fn a_thumbnail_being_loaded_is_not_started_twice() {
        let mut store = ThumbStore::new(64);
        paint(&mut store, &["a"]);
        assert_eq!(drain(&mut store), ["a"]);
        paint(&mut store, &["a"]);
        store.clear();
        paint(&mut store, &["a"]);
        assert!(drain(&mut store).is_empty());

        store.finish("a".to_string(), 7);
        store.begin_frame();
        assert_eq!(store.get_or_queue("a", || ()), Some(&7));
    }

    #[test]
    fn a_screen_larger_than_the_minimum_stays_cached() {
        let keys: Vec<String> = (0..100).map(|i| format!("k{i}")).collect();
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        let mut store = ThumbStore::new(64);
        paint(&mut store, &keys);
        while let Some((key, ())) = store.next_job() {
            store.finish(key, 1);
        }
        paint(&mut store, &keys);
        assert!(drain(&mut store).is_empty(), "visible thumbnails were evicted and queued again");

        // A smaller screen gives the memory back.
        paint(&mut store, &["k0"]);
        assert_eq!(store.capacity(), 64);
    }
}