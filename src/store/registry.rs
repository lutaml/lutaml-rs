//! Ruby `Lutaml::Store::StorageKey`, `ModelRegistration` and `ModelRegistry`
//! parity over neutral records.
//!
//! Rust has no runtime model-class hierarchy, so a registration is keyed by
//! the model class name string and key extraction reads a neutral record
//! object (or an LML `ModelInstance` converted to its neutral map). Subclass
//! matching is therefore exact-name matching; class introspection validation
//! (Ruby `method_defined?`) is a host-only boundary.

use super::{StoreError, StoreResult};
use crate::value::Value;

/// Ruby `StorageKey`: `"ClassName:key_value"` split at the first single
/// colon (ignoring `::` separators inside class names).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StorageKey {
    pub class_name: String,
    pub key_value: String,
}

impl StorageKey {
    pub fn new(class_name: impl Into<String>, key_value: impl Into<String>) -> Self {
        Self {
            class_name: class_name.into(),
            key_value: key_value.into(),
        }
    }

    pub fn parse(input: &str) -> Self {
        let chars: Vec<char> = input.chars().collect();
        for (index, &ch) in chars.iter().enumerate() {
            if ch != ':' {
                continue;
            }
            let prev_colon = index > 0 && chars[index - 1] == ':';
            let next_colon = index + 1 < chars.len() && chars[index + 1] == ':';
            if prev_colon || next_colon {
                continue;
            }
            let class_name: String = chars[..index].iter().collect();
            let key_value: String = chars[index + 1..].iter().collect();
            return Self {
                class_name,
                key_value,
            };
        }
        Self {
            class_name: String::new(),
            key_value: input.to_string(),
        }
    }
}

impl std::fmt::Display for StorageKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.class_name, self.key_value)
    }
}

fn value_to_key_string(value: &Value) -> StoreResult<String> {
    match value {
        Value::Null => Err(StoreError::InvalidKey("key value is nil".into())),
        Value::String(text) => Ok(text.clone()),
        Value::Number(text) => Ok(text.clone()),
        Value::Bool(flag) => Ok(flag.to_string()),
        other => Ok(other.to_json_string()),
    }
}

/// One model registration with its metadata (`ModelRegistration`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRegistration {
    pub model_class: String,
    pub key_field: String,
    pub polymorphic_class_key: Option<String>,
    pub serializer: Option<String>,
    pub dir: Option<String>,
    pub composites: Vec<String>,
}

impl ModelRegistration {
    pub fn new(model_class: impl Into<String>, key_field: impl Into<String>) -> Self {
        Self {
            model_class: model_class.into(),
            key_field: key_field.into(),
            polymorphic_class_key: None,
            serializer: None,
            dir: None,
            composites: Vec::new(),
        }
    }

    pub fn with_polymorphic_class_key(mut self, key: impl Into<String>) -> Self {
        self.polymorphic_class_key = Some(key.into());
        self
    }

    pub fn with_serializer(mut self, serializer: impl Into<String>) -> Self {
        self.serializer = Some(serializer.into());
        self
    }

    pub fn with_dir(mut self, dir: impl Into<String>) -> Self {
        self.dir = Some(dir.into());
        self
    }

    pub fn with_composites(mut self, composites: Vec<String>) -> Self {
        self.composites = composites;
        self
    }

    /// Extract the key value from a neutral record object.
    pub fn extract_key(&self, record: &Value) -> StoreResult<String> {
        let field_name = |name: &str| -> Option<&Value> {
            record
                .as_object()
                .and_then(|object| object.get(name))
                .filter(|value| !value.is_null())
        };
        if let Some(value) = field_name(&self.key_field) {
            return value_to_key_string(value).map_err(|_| {
                StoreError::InvalidKey(format!(
                    "Key field '{}' is nil for {}",
                    self.key_field, self.model_class
                ))
            });
        }
        Err(StoreError::InvalidKey(format!(
            "Key field '{}' is nil for {}",
            self.key_field, self.model_class
        )))
    }

    pub fn polymorphic(&self) -> bool {
        self.polymorphic_class_key.is_some()
    }

    /// Extract the polymorphic class name from a record, falling back to the
    /// registered model class name.
    pub fn extract_polymorphic_class(&self, record: &Value) -> String {
        let Some(key) = &self.polymorphic_class_key else {
            return self.model_class.clone();
        };
        record
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.model_class.clone())
    }

    /// Generate a storage key from a neutral model record.
    pub fn generate_storage_key(&self, record: &Value) -> StoreResult<StorageKey> {
        let key_value = self.extract_key(record)?;
        let class_name = self.extract_polymorphic_class(record);
        Ok(StorageKey::new(class_name, key_value))
    }

    pub fn generate_storage_key_from_value(
        &self,
        key_value: impl Into<String>,
        polymorphic_class: Option<&str>,
    ) -> StorageKey {
        StorageKey::new(polymorphic_class.unwrap_or(&self.model_class), key_value)
    }

    /// Whether a class name is this registration or a Ruby subclass. In the
    /// portable subset class names are exact identifiers (no Ruby class
    /// hierarchy is available).
    pub fn matches_model(&self, model_class: &str) -> bool {
        model_class == self.model_class
    }
}

/// Manages registered models with their key fields and polymorphic
/// configurations (`ModelRegistry`).
#[derive(Clone, Debug, Default)]
pub struct ModelRegistry {
    registrations: Vec<ModelRegistration>,
}

impl ModelRegistry {
    pub fn new(registrations: Vec<ModelRegistration>) -> Self {
        let mut registry = Self::default();
        for registration in registrations {
            registry.register(registration);
        }
        registry
    }

    pub fn register(&mut self, registration: ModelRegistration) -> ModelRegistration {
        if let Some(existing) = self
            .registrations
            .iter_mut()
            .find(|existing| existing.model_class == registration.model_class)
        {
            *existing = registration.clone();
            return registration;
        }
        self.registrations.push(registration.clone());
        registration
    }

    pub fn find_registration(&self, model_class: &str) -> Option<&ModelRegistration> {
        self.registrations
            .iter()
            .find(|registration| registration.model_class == model_class)
    }

    pub fn registered(&self, model_class: &str) -> bool {
        self.find_registration(model_class).is_some()
    }

    pub fn registration_for(&self, model_class: &str) -> StoreResult<&ModelRegistration> {
        self.find_registration(model_class).ok_or_else(|| {
            StoreError::ModelNotRegistered(format!(
                "Model {model_class} is not registered. Register it with: models: [{{ model: {model_class}, key: :key_field }}]"
            ))
        })
    }

    pub fn registered_models(&self) -> Vec<&str> {
        self.registrations
            .iter()
            .map(|registration| registration.model_class.as_str())
            .collect()
    }

    pub fn registrations(&self) -> &[ModelRegistration] {
        &self.registrations
    }

    pub fn is_empty(&self) -> bool {
        self.registrations.is_empty()
    }

    pub fn count(&self) -> usize {
        self.registrations.len()
    }

    pub fn clear(&mut self) {
        self.registrations.clear();
    }
}

/// Convert an LML `ModelInstance` into a neutral record map suitable for
/// registration key extraction and predicates.
pub fn model_instance_record(instance: &crate::lml::ModelInstance) -> Value {
    instance.to_neutral()
}
