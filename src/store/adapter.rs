//! In-memory key-value adapter (`Lutaml::Store::Adapter::Memory`) with
//! insertion-order capacity eviction and optional TTL expiry.

use super::protocol::StoreAdapter;
use super::query::QuerySource;
use super::registry::StorageKey;
use crate::value::{ObjectMap, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

/// Configuration for [`MemoryAdapter`] (`Adapter::Memory.new(...)`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryConfig {
    pub ttl_enabled: bool,
    pub default_ttl: Option<f64>,
    pub max_entries: Option<usize>,
}

/// In-memory key-value adapter preserving insertion order.
#[derive(Clone, Debug, Default)]
pub struct MemoryAdapter {
    data: Vec<(String, Value)>,
    ttl: Vec<(String, f64)>,
    config: MemoryConfig,
    ttl_enabled: bool,
}

impl MemoryAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: MemoryConfig) -> Self {
        let ttl_enabled = config.ttl_enabled;
        Self {
            data: Vec::new(),
            ttl: Vec::new(),
            config,
            ttl_enabled,
        }
    }

    pub fn config(&self) -> &MemoryConfig {
        &self.config
    }

    pub fn ttl_enabled(&self) -> bool {
        self.ttl_enabled
    }

    fn cleanup_expired_if_needed(&mut self) {
        if !self.ttl_enabled || self.ttl.is_empty() {
            return;
        }
        let now = now_seconds();
        if self.ttl.iter().any(|(_, expiry)| now > *expiry) {
            self.cleanup_expired();
        }
    }

    fn evict_oldest_if_needed(&mut self, incoming_key: &str) {
        let Some(max_entries) = self.config.max_entries else {
            return;
        };
        if self.data.iter().any(|(key, _)| key == incoming_key) || self.data.len() < max_entries {
            return;
        }
        if !self.data.is_empty() {
            let oldest = self.data.remove(0).0;
            self.ttl.retain(|(key, _)| key != &oldest);
        }
    }

    pub fn get(&mut self, key: &str) -> Option<Value> {
        self.cleanup_expired_if_needed();
        self.data
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value.clone())
    }

    pub fn exists(&mut self, key: &str) -> bool {
        self.cleanup_expired_if_needed();
        self.data.iter().any(|(candidate, _)| candidate == key)
    }

    pub fn all(&mut self) -> ObjectMap {
        self.cleanup_expired_if_needed();
        ObjectMap::from_pairs(self.data.clone())
    }

    pub fn size(&mut self) -> usize {
        self.cleanup_expired_if_needed();
        self.data.len()
    }

    pub fn keys(&mut self) -> Vec<String> {
        self.cleanup_expired_if_needed();
        self.data.iter().map(|(key, _)| key.clone()).collect()
    }

    pub fn bulk_get(&mut self, keys: &[&str]) -> ObjectMap {
        let mut map = ObjectMap::new();
        for key in keys {
            map.insert(*key, self.get(key).unwrap_or(Value::Null));
        }
        map
    }

    pub fn set(&mut self, key: &str, value: Value) -> Value {
        self.set_with_ttl(key, value, None)
    }

    pub fn set_with_ttl(&mut self, key: &str, value: Value, ttl: Option<f64>) -> Value {
        self.evict_oldest_if_needed(key);
        if let Some(slot) = self.data.iter_mut().find(|(candidate, _)| candidate == key) {
            slot.1 = value.clone();
        } else {
            self.data.push((key.to_string(), value.clone()));
        }
        if self.ttl_enabled {
            let ttl_value = ttl.or(self.config.default_ttl).unwrap_or(3600.0);
            let expires_at = now_seconds() + ttl_value;
            if let Some(slot) = self.ttl.iter_mut().find(|(candidate, _)| candidate == key) {
                slot.1 = expires_at;
            } else {
                self.ttl.push((key.to_string(), expires_at));
            }
        }
        value
    }

    /// Atomic read-modify-write; keeps the key's expiry.
    pub fn update<F: FnOnce(Option<Value>) -> Value>(&mut self, key: &str, f: F) -> Value {
        let old = self.get(key);
        let expiry = self
            .ttl
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, expiry)| *expiry);
        let new_value = f(old);
        self.set(key, new_value.clone());
        if let Some(expiry) = expiry {
            if let Some(slot) = self.ttl.iter_mut().find(|(candidate, _)| candidate == key) {
                slot.1 = expiry;
            } else {
                self.ttl.push((key.to_string(), expiry));
            }
        }
        new_value
    }

    pub fn delete(&mut self, key: &str) -> bool {
        let existed = self.data.iter().any(|(candidate, _)| candidate == key);
        self.data.retain(|(candidate, _)| candidate != key);
        self.ttl.retain(|(candidate, _)| candidate != key);
        existed
    }

    /// Clear the store and return the number of removed entries.
    pub fn clear(&mut self) -> usize {
        let count = self.data.len();
        self.data.clear();
        self.ttl.clear();
        count
    }

    pub fn close(&mut self) {
        self.data.clear();
        self.ttl.clear();
    }

    pub fn bulk_set(&mut self, entries: Vec<(String, Value)>, ttl: Option<f64>) {
        for (key, value) in entries {
            self.set_with_ttl(&key, value, ttl);
        }
    }

    pub fn bulk_delete(&mut self, keys: &[&str]) -> ObjectMap {
        let mut result = ObjectMap::new();
        for key in keys {
            let existed = self.delete(key);
            result.insert(*key, Value::Bool(existed));
        }
        result
    }

    /// Remove expired entries and return how many were removed.
    pub fn cleanup_expired(&mut self) -> usize {
        if !self.ttl_enabled {
            return 0;
        }
        let now = now_seconds();
        let expired: Vec<String> = self
            .ttl
            .iter()
            .filter(|(_, expiry)| now > *expiry)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &expired {
            self.data.retain(|(candidate, _)| candidate != key);
        }
        self.ttl.retain(|(key, _)| !expired.contains(key));
        expired.len()
    }

    pub fn set_ttl(&mut self, key: &str, ttl: Option<f64>) -> bool {
        if !self.ttl_enabled {
            return false;
        }
        if !self.data.iter().any(|(candidate, _)| candidate == key) {
            return false;
        }
        match ttl {
            Some(ttl) => {
                let expires_at = now_seconds() + ttl;
                if let Some(slot) = self.ttl.iter_mut().find(|(candidate, _)| candidate == key) {
                    slot.1 = expires_at;
                } else {
                    self.ttl.push((key.to_string(), expires_at));
                }
            }
            None => self.ttl.retain(|(candidate, _)| candidate != key),
        }
        true
    }

    pub fn get_ttl(&mut self, key: &str) -> Option<f64> {
        if !self.ttl_enabled {
            return None;
        }
        let _ = self.cleanup_expired_if_needed();
        let exists = self.data.iter().any(|(candidate, _)| candidate == key);
        if !exists {
            return None;
        }
        let expiry = self
            .ttl
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, expiry)| *expiry)?;
        let remaining = expiry - now_seconds();
        (remaining > 0.0).then_some(remaining)
    }

    pub fn stats(&mut self) -> MemoryStats {
        self.cleanup_expired_if_needed();
        MemoryStats {
            adapter: "Lutaml::Store::Adapter::Memory",
            size: self.data.len(),
            max_entries: self.config.max_entries,
            ttl_enabled: self.ttl_enabled,
        }
    }
}

/// Stats returned by [`MemoryAdapter::stats`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryStats {
    pub adapter: &'static str,
    pub size: usize,
    pub max_entries: Option<usize>,
    pub ttl_enabled: bool,
}

impl StoreAdapter for MemoryAdapter {
    fn get(&self, key: &str) -> Option<Value> {
        if self.ttl_enabled {
            if let Some((_, expiry)) = self.ttl.iter().find(|(candidate, _)| candidate == key) {
                if now_seconds() > *expiry {
                    return None;
                }
            }
        }
        self.data
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value.clone())
    }

    fn set(&mut self, key: &str, value: Value) {
        MemoryAdapter::set(self, key, value);
    }

    fn delete(&mut self, key: &str) -> bool {
        MemoryAdapter::delete(self, key)
    }

    fn exists(&self, key: &str) -> bool {
        StoreAdapter::get(self, key).is_some()
    }

    fn keys(&self) -> Vec<String> {
        self.data
            .iter()
            .filter(|(key, _)| {
                if !self.ttl_enabled {
                    return true;
                }
                match self.ttl.iter().find(|(candidate, _)| candidate == key) {
                    Some((_, expiry)) => now_seconds() <= *expiry,
                    None => true,
                }
            })
            .map(|(key, _)| key.clone())
            .collect()
    }
}

impl QuerySource for MemoryAdapter {
    fn records_for(&self, model: &str) -> Vec<Value> {
        self.data
            .iter()
            .filter(|(key, _)| StorageKey::parse(key).class_name == model)
            .filter(|(key, _)| {
                if !self.ttl_enabled {
                    return true;
                }
                match self.ttl.iter().find(|(candidate, _)| candidate == key) {
                    Some((_, expiry)) => now_seconds() <= *expiry,
                    None => true,
                }
            })
            .map(|(_, value)| value.clone())
            .collect()
    }
}
