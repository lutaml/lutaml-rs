//! Ruby `Lutaml::Store::BasicStore` parity: a low-level key-value facade over
//! an adapter with optional read-through LRU cache and an event record.

use super::adapter::MemoryAdapter;
use super::cache::{Cache, DEFAULT_MAX_SIZE};
use super::protocol::StoreAdapter;
use super::query::{Query, QuerySource};
use crate::value::{ObjectMap, Value};

/// One emitted store event (`Lutaml::Store::Events`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreEvent {
    pub event: String,
    pub key: Option<String>,
    pub source: Option<String>,
}

/// The low-level key-value store (`BasicStore`).
#[derive(Clone, Debug)]
pub struct BasicStore<A: StoreAdapter = MemoryAdapter> {
    adapter: A,
    cache: Option<Cache>,
    events: Vec<StoreEvent>,
}

impl BasicStore<MemoryAdapter> {
    /// Build the default memory-backed store with a read-through cache.
    pub fn new() -> Self {
        Self::with_adapter(MemoryAdapter::new())
    }
}

impl Default for BasicStore<MemoryAdapter> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A: StoreAdapter> BasicStore<A> {
    /// Wrap an adapter with the default read-through cache.
    pub fn with_adapter(adapter: A) -> Self {
        Self {
            adapter,
            cache: Some(Cache::new(DEFAULT_MAX_SIZE, None)),
            events: Vec::new(),
        }
    }

    pub fn with_cache(adapter: A, cache: Option<Cache>) -> Self {
        Self {
            adapter,
            cache,
            events: Vec::new(),
        }
    }

    pub fn adapter(&self) -> &A {
        &self.adapter
    }

    pub fn adapter_mut(&mut self) -> &mut A {
        &mut self.adapter
    }

    pub fn cache(&self) -> Option<&Cache> {
        self.cache.as_ref()
    }

    pub fn events(&self) -> &[StoreEvent] {
        &self.events
    }

    pub fn get(&mut self, key: &str) -> Option<Value> {
        if let Some(cache) = &mut self.cache {
            if let Some(value) = cache.get(key) {
                self.record("get", Some(key), Some("cache"));
                return Some(value);
            }
        }
        let value = self.adapter.get(key);
        if let (Some(cache), Some(value)) = (&mut self.cache, &value) {
            cache.set(key, value.clone());
        }
        self.record("get", Some(key), Some("adapter"));
        value
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.adapter.set(key, value.clone());
        if let Some(cache) = &mut self.cache {
            cache.set(key, value);
        }
        self.record("set", Some(key), None);
    }

    /// Read-modify-write through the adapter (the block receives the
    /// adapter's current value, not a cached one).
    pub fn update<F: FnOnce(Option<Value>) -> Value>(&mut self, key: &str, f: F) -> Value {
        let old = self.adapter.get(key);
        let new_value = f(old);
        self.adapter.set(key, new_value.clone());
        if let Some(cache) = &mut self.cache {
            cache.set(key, new_value.clone());
        }
        self.record("set", Some(key), None);
        new_value
    }

    pub fn delete(&mut self, key: &str) -> bool {
        let result = self.adapter.delete(key);
        if result {
            if let Some(cache) = &mut self.cache {
                cache.delete(key);
            }
        }
        self.record("delete", Some(key), None);
        result
    }

    pub fn exists(&mut self, key: &str) -> bool {
        if let Some(cache) = &mut self.cache {
            if cache.exists(key) {
                return true;
            }
        }
        self.adapter.exists(key)
    }

    pub fn all(&self) -> ObjectMap {
        let mut map = ObjectMap::new();
        for key in self.adapter.keys() {
            if let Some(value) = self.adapter.get(&key) {
                map.insert(key, value);
            }
        }
        map
    }

    pub fn clear(&mut self) -> usize {
        let keys = self.adapter.keys();
        let count = keys.len();
        for key in keys {
            self.adapter.delete(&key);
        }
        if let Some(cache) = &mut self.cache {
            cache.clear();
        }
        self.record("clear", None, None);
        count
    }

    pub fn size(&self) -> usize {
        self.adapter.keys().len()
    }

    pub fn keys(&self) -> Vec<String> {
        self.adapter.keys()
    }

    pub fn bulk_get(&self, keys: &[&str]) -> ObjectMap {
        let mut map = ObjectMap::new();
        for key in keys {
            map.insert(*key, self.adapter.get(key).unwrap_or(Value::Null));
        }
        map
    }

    pub fn bulk_set(&mut self, entries: Vec<(String, Value)>) {
        for (key, value) in entries {
            self.adapter.set(&key, value.clone());
            if let Some(cache) = &mut self.cache {
                cache.set(&key, value);
            }
        }
    }

    pub fn bulk_delete(&mut self, keys: &[&str]) -> ObjectMap {
        let mut result = ObjectMap::new();
        for key in keys {
            let existed = self.adapter.delete(key);
            if existed {
                if let Some(cache) = &mut self.cache {
                    cache.delete(key);
                }
            }
            result.insert(*key, Value::Bool(existed));
        }
        result
    }

    pub fn cache_stats(&self) -> Option<(usize, usize, Option<f64>)> {
        self.cache
            .as_ref()
            .map(|cache| (cache.size(), cache.max_size(), cache.ttl()))
    }

    pub fn close(&mut self) {
        let keys = self.adapter.keys();
        for key in keys {
            self.adapter.delete(&key);
        }
        if let Some(cache) = &mut self.cache {
            cache.clear();
        }
    }

    fn record(&mut self, event: &str, key: Option<&str>, source: Option<&str>) {
        self.events.push(StoreEvent {
            event: event.to_string(),
            key: key.map(str::to_string),
            source: source.map(str::to_string),
        });
    }
}

impl<A: StoreAdapter + QuerySource> BasicStore<A> {
    /// Execute a query plan against this store's model records.
    pub fn execute_query(&self, query: &Query) -> Vec<Value> {
        query.to_a(self)
    }

    pub fn query(&self, model: &str) -> Query {
        Query::new(model)
    }
}

impl<A: StoreAdapter + QuerySource> QuerySource for BasicStore<A> {
    fn records_for(&self, model: &str) -> Vec<Value> {
        self.adapter.records_for(model)
    }
}
