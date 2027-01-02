//! Serialization mapping profiles (Ruby lutaml#176).
//!
//! Ruby lets a model declare named complete mappings per format
//! (`json :compact do ... end`) and select one per call with `mapping:
//! :compact`, symmetrically for parse and serialization. The base mapping is
//! untouched, unknown names raise `UnknownMappingError`, and a child model
//! keeps its own base mapping.
//!
//! The Ruby LML v2 exporter does not project named profiles, so this module
//! is the Rust-native profile table: callers declare profile mappings next to
//! a portable [`Bundle`] and compile a profile plan graph. Only the root
//! model's mapping is substituted; referenced child plans keep the bundle's
//! base mappings. Hash, JSONL and YAMLS profiles compile through the same
//! substitution: the Hash profile fills `mappings.hash`, JSONL fills
//! `mappings.jsonl` and YAMLS fills `mappings.yamls`, matching Ruby's
//! `hsh`/`jsonl`/`yamls` mapping classes and per-format selection.

use super::plan::compile_plan_graph;
use crate::contracts::{Bundle, ContractError, ErrorReason, KeyMapping, XmlMapping};
use crate::plan::{PlanFormat, PlanGraph};
use std::collections::BTreeMap;
use std::fmt;

/// The mapping carried by one profile. JSON, YAML, YAMLS, JSONL, TOML and
/// Hash profiles use a key mapping; XML profiles use an XML mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileMapping {
    Key(KeyMapping),
    Xml(XmlMapping),
}

/// Named serialization profile failures mirroring Ruby's errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileError {
    /// Ruby `UnknownMappingError`.
    UnknownMapping { format: PlanFormat, name: String },
    /// A mapping of the wrong class/format was declared for a profile.
    InvalidMapping { format: PlanFormat, reason: String },
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownMapping { format, name } => {
                let format = format.as_str();
                let dsl = if format == "hash" { "hsh" } else { format };
                write!(
                    f,
                    "unknown {format} mapping profile :{name} — declare it with `{dsl} :{name} do ... end` or wire it with `mapping :{name}, mapping`"
                )
            }
            Self::InvalidMapping { format, reason } => {
                write!(f, "invalid {} mapping profile: {reason}", format.as_str())
            }
        }
    }
}

impl std::error::Error for ProfileError {}

impl ProfileError {
    /// Converts the profile error into the shared structured contract error.
    pub fn to_contract_error(&self, model_id: Option<&str>) -> Box<ContractError> {
        let format = match self {
            Self::UnknownMapping { format, .. } | Self::InvalidMapping { format, .. } => {
                Some(format.as_str().to_owned())
            }
        };
        Box::new(ContractError {
            reason: ErrorReason::UnsupportedMapping,
            model_id: model_id.map(str::to_owned),
            attribute: None,
            format,
            rule: Some("mapping-profile".into()),
            location: String::new(),
            klass: model_id.map(str::to_owned),
            detail: Some(self.to_string()),
        })
    }
}

fn variant_matches(format: PlanFormat, mapping: &ProfileMapping) -> bool {
    match format {
        PlanFormat::Xml => matches!(mapping, ProfileMapping::Xml(_)),
        PlanFormat::Json
        | PlanFormat::Yaml
        | PlanFormat::Yamls
        | PlanFormat::Jsonl
        | PlanFormat::Toml
        | PlanFormat::Hash => matches!(mapping, ProfileMapping::Key(_)),
    }
}

fn mapping_class(format: PlanFormat) -> &'static str {
    match format {
        PlanFormat::Xml => "XmlMapping",
        PlanFormat::Json => "Json::Mapping",
        PlanFormat::Yaml => "Yaml::Mapping",
        PlanFormat::Yamls => "Yamls::Mapping",
        PlanFormat::Toml => "Toml::Mapping",
        PlanFormat::Hash => "HashFormat::Mapping",
        PlanFormat::Jsonl => "Jsonl::Mapping",
    }
}

/// Named serialization profiles per model and format.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SerializationProfiles {
    /// model id -> profile name -> (declared format, mapping).
    profiles: BTreeMap<String, BTreeMap<String, (PlanFormat, ProfileMapping)>>,
}

impl SerializationProfiles {
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares a named profile; re-declaring the same name replaces it
    /// (Ruby `json :compact do ... end` replacement semantics). The mapping
    /// class must match the declared format.
    pub fn declare(
        &mut self,
        model_id: &str,
        name: &str,
        format: PlanFormat,
        mapping: ProfileMapping,
    ) -> Result<(), ProfileError> {
        if !variant_matches(format, &mapping) {
            let got = match mapping {
                ProfileMapping::Key(_) => "KeyMapping",
                ProfileMapping::Xml(_) => "XmlMapping",
            };
            return Err(ProfileError::InvalidMapping {
                format,
                reason: format!(
                    "mapping must be a {} mapping, got {got}",
                    mapping_class(format)
                ),
            });
        }
        self.profiles
            .entry(model_id.to_owned())
            .or_default()
            .insert(name.to_owned(), (format, mapping));
        Ok(())
    }

    /// Removes a named profile for one format (Ruby `mapping :name, nil,
    /// format: :json`). Returns whether a profile was removed.
    pub fn remove(&mut self, model_id: &str, name: &str, format: PlanFormat) -> bool {
        let Some(model) = self.profiles.get_mut(model_id) else {
            return false;
        };
        if model
            .get(name)
            .is_some_and(|(declared, _)| *declared == format)
        {
            model.remove(name);
            true
        } else {
            false
        }
    }

    /// Declared profile names for one model and format (Ruby
    /// `serialization_mappings(format).keys`).
    pub fn names(&self, model_id: &str, format: PlanFormat) -> Vec<String> {
        self.profiles
            .get(model_id)
            .map(|model| {
                model
                    .iter()
                    .filter(|(_, (declared, _))| *declared == format)
                    .map(|(name, _)| name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Resolves one named profile for a model and format. A profile declared
    /// for another format is unknown for this format (Ruby keys named
    /// mappings by format).
    pub fn resolve(
        &self,
        model_id: &str,
        format: PlanFormat,
        name: &str,
    ) -> Result<&ProfileMapping, ProfileError> {
        self.profiles
            .get(model_id)
            .and_then(|model| model.get(name))
            .filter(|(declared, _)| *declared == format)
            .map(|(_, mapping)| mapping)
            .ok_or_else(|| ProfileError::UnknownMapping {
                format,
                name: name.to_owned(),
            })
    }

    /// Selects the base mapping (`None`) or a named profile (`Some`).
    pub fn mapping_for(
        &self,
        model_id: &str,
        format: PlanFormat,
        selected: Option<&str>,
        base: ProfileMapping,
    ) -> Result<ProfileMapping, ProfileError> {
        match selected {
            None => Ok(base),
            Some(name) => self.resolve(model_id, format, name).cloned(),
        }
    }

    /// Compiles a plan graph with the root model's mapping replaced by the
    /// selected profile. Child models keep their bundle base mappings, and
    /// the caller's bundle is never mutated.
    pub fn plan_graph_for(
        &self,
        bundle: &Bundle,
        format: PlanFormat,
        model_id: &str,
        selection: Option<&str>,
    ) -> Result<PlanGraph, Box<ContractError>> {
        let Some(name) = selection else {
            return compile_plan_graph(bundle, format);
        };
        let mapping = self
            .resolve(model_id, format, name)
            .map_err(|error| error.to_contract_error(Some(model_id)))?;
        let mut bundle = bundle.clone();
        apply_profile_mapping(&mut bundle, format, model_id, mapping)
            .map_err(|error| error.to_contract_error(Some(model_id)))?;
        compile_plan_graph(&bundle, format).map_err(|error| annotate_model(error, model_id))
    }
}

fn apply_profile_mapping(
    bundle: &mut Bundle,
    format: PlanFormat,
    model_id: &str,
    mapping: &ProfileMapping,
) -> Result<(), ProfileError> {
    let Some(model) = bundle.models.get_mut(model_id) else {
        return Err(ProfileError::UnknownMapping {
            format,
            name: format!("{model_id} not bundled"),
        });
    };
    match (format, mapping) {
        (PlanFormat::Json, ProfileMapping::Key(key)) => model.mappings.json = Some(key.clone()),
        (PlanFormat::Jsonl, ProfileMapping::Key(key)) => {
            model.mappings.jsonl = Some(Box::new(key.clone()))
        }
        (PlanFormat::Yaml, ProfileMapping::Key(key)) => model.mappings.yaml = Some(key.clone()),
        (PlanFormat::Yamls, ProfileMapping::Key(key)) => {
            model.mappings.yamls = Some(Box::new(key.clone()))
        }
        (PlanFormat::Toml, ProfileMapping::Key(key)) => model.mappings.toml = Some(key.clone()),
        (PlanFormat::Hash, ProfileMapping::Key(key)) => {
            model.mappings.hash = Some(Box::new(key.clone()))
        }
        (PlanFormat::Xml, ProfileMapping::Xml(xml)) => {
            model.mappings.xml = Some(Box::new(xml.clone()))
        }
        (format, _) => {
            return Err(ProfileError::InvalidMapping {
                format,
                reason: format!(
                    "mapping must be a {} mapping, got a mismatched mapping class",
                    mapping_class(format)
                ),
            })
        }
    }
    Ok(())
}

fn annotate_model(error: Box<ContractError>, model_id: &str) -> Box<ContractError> {
    let mut error = error;
    if error.model_id.is_none() {
        error.model_id = Some(model_id.to_owned());
    }
    error
}
