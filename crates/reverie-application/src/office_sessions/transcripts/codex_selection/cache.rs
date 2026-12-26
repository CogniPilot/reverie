use hashlink::LinkedHashMap;
use std::{hash::Hash, sync::Mutex};

pub(super) struct Recent<K, V, const CAPACITY: usize>(Mutex<LinkedHashMap<K, V>>);

impl<K: Eq + Hash, V, const CAPACITY: usize> Default for Recent<K, V, CAPACITY> {
    fn default() -> Self {
        Self(Mutex::new(LinkedHashMap::new()))
    }
}

impl<K: Eq + Hash, V: Clone, const CAPACITY: usize> Recent<K, V, CAPACITY> {
    pub(super) fn get(&self, key: &K) -> Option<V> {
        self.0.lock().ok()?.to_back(key).cloned()
    }

    pub(super) fn put(&self, key: K, value: V) {
        if let Ok(mut cache) = self.0.lock() {
            cache.insert(key, value);
            if cache.len() > CAPACITY {
                cache.pop_front();
            }
        }
    }
}
