//! Shared portable-v2 data and code generation contracts.
//!
//! Validation/loading and target emitters are separate modules, integrated by
//! their owners. Deserializing these types alone does not validate graph closure.
#![allow(clippy::result_large_err)]
pub mod capability;
pub mod contracts;
pub use contracts::*;

pub mod edit;

#[cfg(all(feature = "generator", feature = "toml"))]
extern crate self as lutaml_rs;

#[cfg(feature = "generator")]
pub mod artifacts;
#[cfg(feature = "canon")]
pub mod canon;
#[cfg(feature = "generator")]
pub mod codecs;
pub mod executor;
#[cfg(feature = "generator")]
pub mod generator;
#[cfg(feature = "grammar")]
pub mod grammar;
pub mod graph;
pub mod host;
pub mod json_options;
pub mod jsonld;
pub mod lanes;
#[cfg(feature = "generator")]
pub mod lml;
pub mod plan;
#[cfg(feature = "generator")]
pub mod portable;
pub mod rdf;
pub mod registry;
pub mod resolution;
#[cfg(feature = "generator")]
pub mod store;
pub mod stream;
#[cfg(feature = "toml")]
#[doc(hidden)]
#[path = "codecs/toml.rs"]
pub mod toml_rt;
pub mod turtle;
pub mod validation;
pub mod value;
pub mod values;
pub mod vcard;
pub mod vformat;
pub mod vobject;
#[cfg(feature = "wasm")]
pub mod wasm;
pub mod xml;
pub mod yaml_options;
#[cfg(feature = "generator")]
pub mod yamlld;
