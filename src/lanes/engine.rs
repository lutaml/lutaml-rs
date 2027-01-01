//! Request-time adapter engine selection (lutaml-rs#153).
//!
//! Ruby resolves a per-format engine name (`standard`, `oj`, `multi_json`,
//! `yeptris`, `teptris`, `leptris`, `moxml`, `nokogiri`, ...) against
//! registered adapter classes. Rust has no runtime plugin registry: engine
//! selection is an explicit request-time mapping from those Ruby names onto
//! the lanes compiled into this build. No environment variable or
//! configuration file participates; an unavailable engine returns a named
//! [`EngineSelection::Unavailable`] and an unknown name returns
//! [`EngineError::UnknownAdapter`].

use super::LaneFamily;
use crate::plan::PlanFormat;
use serde::Serialize;
use std::fmt;

/// The resolved engine for one format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineSelection {
    /// A native serialization lane compiled into this build.
    Lane(LaneFamily),
    /// The generated host codec (serde_json JSON or moxml XML binding).
    HostCodec,
    /// The engine name is known to Ruby but cannot run in this build.
    Unavailable {
        engine: &'static str,
        reason: &'static str,
    },
}

impl EngineSelection {
    /// Whether the selected engine can execute in this build.
    pub fn is_available(self) -> bool {
        !matches!(self, Self::Unavailable { .. })
    }

    /// The lane family, when a native lane was selected.
    pub fn lane(self) -> Option<LaneFamily> {
        match self {
            Self::Lane(family) => Some(family),
            _ => None,
        }
    }

    /// A stable display name for the selection.
    pub fn describe(self) -> String {
        match self {
            Self::Lane(family) => format!("lane:{}", family.as_str()),
            Self::HostCodec => "host-codec".to_owned(),
            Self::Unavailable { engine, reason } => format!("unavailable:{engine} ({reason})"),
        }
    }
}

/// One engine name Ruby exposes for a format, with its Rust availability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct EngineSpec {
    pub name: &'static str,
    pub selection: EngineKind,
}

/// The portable class of an engine name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    Lane,
    HostCodec,
    RubyHostOnly,
}

/// Engine selection failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineError {
    /// Ruby's `UnknownAdapterTypeError` shape.
    UnknownAdapter {
        format: PlanFormat,
        engine: String,
        available: Vec<&'static str>,
    },
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAdapter {
                format,
                engine,
                available,
            } => {
                write!(
                    f,
                    "Unknown adapter type: `{engine}` for `{format}` format. Available adapters for `{format}`: {}",
                    available
                        .iter()
                        .map(|name| format!("`{name}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
    }
}

impl std::error::Error for EngineError {}

/// The engine names Ruby registers for each format.
pub fn engine_names(format: PlanFormat) -> &'static [&'static str] {
    match format {
        PlanFormat::Xml => &["moxml", "leptris", "nokogiri", "rexml"],
        PlanFormat::Json => &["standard", "standard_json", "multi_json", "oj", "yeptris"],
        PlanFormat::Yaml | PlanFormat::Yamls => &["standard", "standard_yaml", "yeptris"],
        PlanFormat::Toml => &["teptris", "tomlib", "toml_rb"],
        PlanFormat::Hash => &["standard", "standard_hash"],
        PlanFormat::Jsonl => &["standard", "standard_json", "multi_json", "oj", "yeptris"],
    }
}

/// The compiled engine specs for a format.
pub fn engine_specs(format: PlanFormat) -> Vec<EngineSpec> {
    engine_names(format)
        .iter()
        .map(|name| EngineSpec {
            name,
            selection: match (format, *name) {
                (PlanFormat::Xml, "leptris")
                | (PlanFormat::Json | PlanFormat::Jsonl, "yeptris")
                | (
                    PlanFormat::Yaml | PlanFormat::Yamls,
                    "standard" | "standard_yaml" | "yeptris",
                )
                | (PlanFormat::Toml, "teptris") => EngineKind::Lane,
                (PlanFormat::Xml, "moxml")
                | (PlanFormat::Json | PlanFormat::Jsonl, "standard" | "standard_json")
                | (PlanFormat::Hash, "standard" | "standard_hash") => EngineKind::HostCodec,
                _ => EngineKind::RubyHostOnly,
            },
        })
        .collect()
}

/// A native adapter/format selection capability probe for one engine name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EngineProbe {
    pub format: PlanFormat,
    pub name: &'static str,
    pub kind: EngineKind,
    pub available: bool,
    pub selection: String,
    pub refusal_clause: Option<&'static str>,
}

/// Probes one Ruby adapter engine name: its portable class, whether this
/// build can execute it, and the refusal clause for a Ruby-host-only engine.
pub fn engine_probe(format: PlanFormat, engine: &str) -> Result<EngineProbe, EngineError> {
    let selection = select_engine(format, Some(engine))?;
    let spec = engine_specs(format)
        .into_iter()
        .find(|spec| spec.name.eq_ignore_ascii_case(engine.trim()))
        .ok_or_else(|| EngineError::UnknownAdapter {
            format,
            engine: engine.to_owned(),
            available: engine_names(format).to_vec(),
        })?;
    let refusal_clause = if spec.selection == EngineKind::RubyHostOnly {
        Some(crate::capability::FORMAT_ENGINE_SELECTION_RUBY_ENGINE.id)
    } else {
        None
    };
    Ok(EngineProbe {
        format,
        name: spec.name,
        kind: spec.selection,
        available: selection.is_available(),
        selection: selection.describe(),
        refusal_clause,
    })
}

/// Probes every engine name Ruby exposes for a format.
pub fn engine_probes(format: PlanFormat) -> Vec<EngineProbe> {
    engine_names(format)
        .iter()
        .filter_map(|name| engine_probe(format, name).ok())
        .collect()
}

/// The default compiled engine for a format when no engine is requested.
pub fn default_engine(format: PlanFormat) -> EngineSelection {
    match format {
        PlanFormat::Xml => {
            if cfg!(feature = "leptris") {
                EngineSelection::Lane(LaneFamily::Leptris)
            } else if cfg!(feature = "xml") {
                EngineSelection::HostCodec
            } else {
                EngineSelection::Unavailable {
                    engine: "moxml",
                    reason: "the xml feature (moxml binding) is not compiled",
                }
            }
        }
        PlanFormat::Json => {
            if cfg!(feature = "yaml") {
                EngineSelection::Lane(LaneFamily::Yeptris)
            } else {
                EngineSelection::HostCodec
            }
        }
        PlanFormat::Yaml | PlanFormat::Yamls => {
            if cfg!(feature = "yaml") {
                EngineSelection::Lane(LaneFamily::Yeptris)
            } else {
                EngineSelection::Unavailable {
                    engine: "yeptris",
                    reason: "the yeptris lane feature (`yaml`) is not compiled",
                }
            }
        }
        PlanFormat::Jsonl => {
            if cfg!(feature = "yaml") {
                EngineSelection::Lane(LaneFamily::Yeptris)
            } else {
                EngineSelection::HostCodec
            }
        }
        PlanFormat::Toml => {
            if cfg!(feature = "toml") {
                EngineSelection::Lane(LaneFamily::Teptris)
            } else {
                EngineSelection::Unavailable {
                    engine: "teptris",
                    reason: "the teptris lane feature (`toml`) is not compiled",
                }
            }
        }
        PlanFormat::Hash => EngineSelection::HostCodec,
    }
}

fn unavailable(engine: &'static str, reason: &'static str) -> EngineSelection {
    EngineSelection::Unavailable { engine, reason }
}

/// Resolves an explicit Ruby engine name (or the compiled default for
/// `None`) for a format.
pub fn select_engine(
    format: PlanFormat,
    engine: Option<&str>,
) -> Result<EngineSelection, EngineError> {
    let Some(engine) = engine else {
        return Ok(default_engine(format));
    };
    let name = engine.trim().to_ascii_lowercase();
    let selection = match (format, name.as_str()) {
        (PlanFormat::Xml, "leptris") => {
            if cfg!(feature = "leptris") {
                EngineSelection::Lane(LaneFamily::Leptris)
            } else {
                unavailable(
                    "leptris",
                    "the leptris lane feature is not compiled into this build",
                )
            }
        }
        (PlanFormat::Xml, "moxml") => {
            if cfg!(feature = "xml") {
                EngineSelection::HostCodec
            } else {
                unavailable("moxml", "the xml feature (moxml binding) is not compiled")
            }
        }
        (PlanFormat::Xml, "nokogiri") => unavailable(
            "nokogiri",
            "Nokogiri is a Ruby host engine; Rust uses the moxml binding or leptris lane",
        ),
        (PlanFormat::Xml, "rexml") => unavailable(
            "rexml",
            "REXML is a deprecated Ruby host engine; Rust uses the moxml binding or leptris lane",
        ),
        (PlanFormat::Json | PlanFormat::Jsonl, "standard" | "standard_json") => {
            EngineSelection::HostCodec
        }
        (PlanFormat::Json | PlanFormat::Jsonl, "yeptris") => {
            if cfg!(feature = "yaml") {
                EngineSelection::Lane(LaneFamily::Yeptris)
            } else {
                unavailable(
                    "yeptris",
                    "the yeptris lane feature (`yaml`) is not compiled into this build",
                )
            }
        }
        (PlanFormat::Json | PlanFormat::Jsonl, "oj") => unavailable(
            "oj",
            "Oj is a Ruby host gem; Rust uses the yeptris lane or the serde_json host codec",
        ),
        (PlanFormat::Json | PlanFormat::Jsonl, "multi_json") => unavailable(
            "multi_json",
            "MultiJson is a Ruby host gem; Rust uses the yeptris lane or the serde_json host codec",
        ),
        (PlanFormat::Yaml | PlanFormat::Yamls, "standard" | "standard_yaml" | "yeptris") => {
            if cfg!(feature = "yaml") {
                EngineSelection::Lane(LaneFamily::Yeptris)
            } else {
                unavailable(
                    "yeptris",
                    "the yeptris lane feature (`yaml`) is not compiled into this build",
                )
            }
        }
        (PlanFormat::Toml, "teptris") => {
            if cfg!(feature = "toml") {
                EngineSelection::Lane(LaneFamily::Teptris)
            } else {
                unavailable(
                    "teptris",
                    "the teptris lane feature (`toml`) is not compiled into this build",
                )
            }
        }
        (PlanFormat::Toml, "tomlib") => unavailable(
            "tomlib",
            "tomlib is a Ruby host gem; Rust uses the teptris lane",
        ),
        (PlanFormat::Toml, "toml_rb") => unavailable(
            "toml_rb",
            "toml-rb is a Ruby host gem; Rust uses the teptris lane",
        ),
        (PlanFormat::Hash, "standard" | "standard_hash") => EngineSelection::HostCodec,
        _ => {
            return Err(EngineError::UnknownAdapter {
                format,
                engine: engine.to_owned(),
                available: engine_names(format).to_vec(),
            })
        }
    };
    Ok(selection)
}

/// Whether an explicit engine name resolves to a runnable selection.
pub fn engine_available(format: PlanFormat, engine: &str) -> bool {
    select_engine(format, Some(engine)).is_ok_and(|selection| selection.is_available())
}
