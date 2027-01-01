//! Ruby YAML representation options and host boundaries.
//!
//! Ruby's standard YAML adapter passes `to_yaml(options)` straight to
//! `YAML.dump`, whose Psych representation options are `indentation`
//! (default 2), `line_width` (default 80), `canonical` (default false) and
//! `header` (default false). The yeptris-generated Rust writer reproduces
//! the Psych-compatible default layout byte for byte; any non-default
//! representation request refuses with the named
//! `format.yaml.representation-options` clause, mirroring the YAML-LD
//! boundary. Ruby's Hash and TOML adapters accept and ignore option
//! arguments (`to_hash(_options = {})`, `to_toml(*)`), so there is no
//! portable option surface for them.

use crate::capability::{clause_detail, FORMAT_YAML_REPRESENTATION_OPTIONS};
use crate::contracts::{ContractError, ErrorReason};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Ruby Psych dump/representation options accepted by `to_yaml(options)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct YamlSerializeOptions {
    pub indentation: i64,
    pub line_width: i64,
    pub canonical: bool,
    pub header: bool,
}

impl Default for YamlSerializeOptions {
    fn default() -> Self {
        Self {
            indentation: 2,
            line_width: 80,
            canonical: false,
            header: false,
        }
    }
}

impl YamlSerializeOptions {
    /// Whether these options select the deterministic default layout.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Rejects any non-default Psych representation option with the named
    /// `format.yaml.representation-options` refusal.
    pub fn validate(&self) -> Result<(), YamlOptionError> {
        if self.is_default() {
            Ok(())
        } else {
            Err(YamlOptionError {
                detail: format!(
                    "expected Psych defaults (indentation 2, line_width 80, canonical false, header false), got indentation {}, line_width {}, canonical {}, header {}",
                    self.indentation, self.line_width, self.canonical, self.header
                ),
            })
        }
    }
}

/// A refused Psych representation option set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YamlOptionError {
    pub detail: String,
}

impl fmt::Display for YamlOptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&clause_detail(
            &FORMAT_YAML_REPRESENTATION_OPTIONS,
            &self.detail,
        ))
    }
}

impl std::error::Error for YamlOptionError {}

impl YamlOptionError {
    /// The stable refusal clause id carried by this error.
    pub fn refusal_clause(&self) -> &'static str {
        FORMAT_YAML_REPRESENTATION_OPTIONS.id
    }

    /// Converts the refusal into the shared structured contract error.
    pub fn to_contract_error(&self, model_id: Option<&str>) -> Box<ContractError> {
        Box::new(ContractError {
            reason: ErrorReason::UnsupportedMapping,
            model_id: model_id.map(str::to_owned),
            attribute: None,
            format: Some("yaml".to_owned()),
            rule: None,
            location: "/output".to_owned(),
            klass: model_id.map(str::to_owned),
            detail: Some(self.to_string()),
        })
    }
}

/// Validates options for a generated `write_*_yaml_with_options` entry point.
pub fn ensure_default(
    options: &YamlSerializeOptions,
    model_id: &str,
) -> Result<(), Box<ContractError>> {
    options
        .validate()
        .map_err(|error| error.to_contract_error(Some(model_id)))
}

/// Builds YAML representation options from a Ruby-style option map. Unset
/// keys keep the Psych defaults; unknown LutaML or generator keys are
/// ignored because Ruby's `to_yaml(options)` forwards only Psych's options.
pub fn filter_yaml_options(
    options: &serde_json::Map<String, serde_json::Value>,
) -> Result<YamlSerializeOptions, YamlOptionError> {
    let mut filtered = YamlSerializeOptions::default();
    for (key, value) in options {
        match key.as_str() {
            "indentation" => {
                filtered.indentation = value.as_i64().ok_or_else(|| YamlOptionError {
                    detail: "indentation must be an Integer".to_owned(),
                })?;
            }
            "line_width" => {
                filtered.line_width = value.as_i64().ok_or_else(|| YamlOptionError {
                    detail: "line_width must be an Integer".to_owned(),
                })?;
            }
            "canonical" => {
                filtered.canonical = value.as_bool().ok_or_else(|| YamlOptionError {
                    detail: "canonical must be true or false".to_owned(),
                })?;
            }
            "header" => {
                filtered.header = value.as_bool().ok_or_else(|| YamlOptionError {
                    detail: "header must be true or false".to_owned(),
                })?;
            }
            _ => {}
        }
    }
    Ok(filtered)
}
