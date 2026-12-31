//! Ruby `Lutaml::Store::Cache` parity: an insertion-ordered LRU cache with
//! optional TTL expiry.

use crate::value::Value;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

/// Default maximum cache size (`Cache::DEFAULT_MAX_SIZE`).
pub const DEFAULT_MAX_SIZE: usize = 1000;

#[derive(Clone, Debug)]
struct CacheEntry {
    value: Value,
    timestamp: f64,
}

/// An LRU cache with optional TTL (`Lutaml::Store::Cache`). Re-inserting a
/// key moves it to the newest position; reads refresh recency.
#[derive(Clone, Debug)]
pub struct Cache {
    max_size: usize,
    ttl: Option<f64>,
    data: Vec<(String, CacheEntry)>,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_SIZE, None)
    }
}

impl Cache {
    pub fn new(max_size: usize, ttl: Option<f64>) -> Self {
        Self {
            max_size,
            ttl,
            data: Vec::new(),
        }
    }

    pub fn get(&mut self, key: &str) -> Option<Value> {
        let index = self
            .data
            .iter()
            .position(|(candidate, _)| candidate == key)?;
        if self.expired(&self.data[index].1) {
            return None;
        }
        let entry = self.data.remove(index);
        let value = entry.1.value.clone();
        self.data.push(entry);
        Some(value)
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.data.retain(|(candidate, _)| candidate != key);
        self.data.push((
            key.to_string(),
            CacheEntry {
                value,
                timestamp: now_seconds(),
            },
        ));
        while self.data.len() > self.max_size {
            self.data.remove(0);
        }
    }

    pub fn delete(&mut self, key: &str) -> bool {
        let before = self.data.len();
        self.data.retain(|(candidate, _)| candidate != key);
        self.data.len() != before
    }

    pub fn exists(&mut self, key: &str) -> bool {
        self.data
            .iter()
            .find(|(candidate, _)| candidate == key)
            .is_some_and(|(_, entry)| !self.expired(entry))
    }

    pub fn clear(&mut self) {
        self.data.clear();
    }

    pub fn size(&self) -> usize {
        self.data.len()
    }

    pub fn max_size(&self) -> usize {
        self.max_size
    }

    pub fn ttl(&self) -> Option<f64> {
        self.ttl
    }

    pub fn keys(&self) -> Vec<&str> {
        self.data.iter().map(|(key, _)| key.as_str()).collect()
    }

    /// Remove expired entries and return how many were removed.
    pub fn cleanup_expired(&mut self) -> usize {
        let before = self.data.len();
        let ttl = self.ttl;
        self.data
            .retain(|(_, entry)| ttl.is_none_or(|ttl| now_seconds() - entry.timestamp < ttl));
        before - self.data.len()
    }

    fn expired(&self, entry: &CacheEntry) -> bool {
        self.ttl
            .is_some_and(|ttl| now_seconds() - entry.timestamp >= ttl)
    }
}
