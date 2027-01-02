//! Ruby YAML representation options and their yeptris mapping.
//!
//! Ruby's standard YAML adapter and YAML-LD adapter pass `to_yaml(options)`
//! straight to `YAML.dump`, whose Psych representation options are
//! `indentation` (default 2), `line_width` (unset by default; `-1` means
//! unlimited), `canonical` (default false) and `header` (default false).
//! Psych always writes the leading `---` document marker (`implicit =
//! false`) and builds the scalar styles in `Psych::Visitors::YAMLTree`
//! before the libyaml emitter lays them out.
//!
//! The Psych-compatible default layout is emitted by the existing
//! Psych block emitter. Every non-default layout keeps those Psych scalar
//! styles and is re-emitted through yeptris `EmitOptions` with
//! `EmitOptions::psych(true)` (Psych YAMLTree scalar-style parity,
//! including folded `>-` blocks, Psych quoting and null rendering, and the
//! forced `---`), the effective `indent`, the raw `line_width`, the
//! `%YAML 1.1` directive via `EmitOptions::header(true)` and the
//! Psych/libyaml canonical document via `EmitOptions::canonical(true)`.
//! Psych's raw `line_width` selects YAMLTree's folded style even where
//! libyaml clamps the folding column, so `Some(0)` and widths at or below
//! twice the indent remain distinct from `None`.
//!
//! Psych's leaf roots (null, empty mapping, empty sequence) are rendered
//! inline (`---`, `--- {}`, `--- []`); yeptris places empty collections on
//! the following line, so the non-canonical leaf-root layout stays on the
//! Psych block emitter. Canonical leaf roots match Psych through yeptris.
//! Ruby's Hash and TOML adapters accept and ignore option arguments
//! (`to_hash(_options = {})`, `to_toml(*)`), so there is no portable option
//! surface for them.

use crate::capability::{clause_detail, FORMAT_YAML_REPRESENTATION_OPTIONS};
use crate::contracts::{ContractError, ErrorReason};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Ruby Psych dump/representation options accepted by `to_yaml(options)`.
///
/// `line_width: None` is Psych's absent option: no YAMLTree folded-style
/// selection, and libyaml's default 80-column width. `Some(-1)` is unlimited
/// (`YAML.dump(..., line_width: -1)`), `Some(n)` folds at `n` columns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct YamlSerializeOptions {
    pub indentation: i64,
    pub line_width: Option<i64>,
    pub canonical: bool,
    pub header: bool,
}

impl Default for YamlSerializeOptions {
    fn default() -> Self {
        Self {
            indentation: 2,
            line_width: None,
            canonical: false,
            header: false,
        }
    }
}

/// The effective emission plan for one value under [`YamlSerializeOptions`].
///
/// Generated YAML codecs pass this plan to the shared
/// `yaml_psych_dump_with_options` runtime: `default_layout` selects the
/// byte-stable Psych default emitter directly (when `header` is false),
/// otherwise the Psych-styled document is re-emitted through yeptris with
/// `EmitOptions::psych(true)` plus the plan's `indent`, raw `line_width`,
/// `canonical` and `header` settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct YamlEmitPlan {
    /// Effective libyaml `best_indent` (`2..=9`; out-of-range values reset
    /// to 2 exactly as libyaml does).
    pub indent: u8,
    /// Raw Psych `line_width` option: `None` is Psych's absent option (no
    /// YAMLTree folded-style selection and libyaml's default 80-column
    /// width), `Some(-1)` is unlimited, `Some(n)` folds at `n` columns.
    /// Widths at or below twice the indent still select Psych's folded
    /// block scalar style and are therefore kept unclamped.
    pub line_width: Option<i64>,
    /// Psych `canonical: true`: emit Psych's libyaml canonical document.
    pub canonical: bool,
    /// Psych `header: true`: emit the leading `%YAML 1.1` directive.
    pub header: bool,
    /// True when the requested layout is byte-identical to Psych's default
    /// layout, so the default Psych emitter is used without a yeptris pass.
    pub default_layout: bool,
}

impl YamlSerializeOptions {
    /// Whether these options select the Psych default layout.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Validates the option values Psych validates before emitting.
    ///
    /// Negative `line_width` other than `-1` is a Ruby `ArgumentError`; a
    /// width above the C `int` range is a Ruby `RangeError`. `indentation`
    /// out of libyaml's `2..=9` range is reset to 2 (Psych's behavior), not
    /// refused. Every valid value in the option matrix emits Psych's bytes.
    pub fn validate(&self) -> Result<(), YamlOptionError> {
        if let Some(width) = self.line_width {
            if width < -1 {
                return Err(YamlOptionError::new(format!(
                    "Invalid line_width {width}, must be non-negative or -1 for unlimited."
                )));
            }
            if width > i64::from(i32::MAX) {
                return Err(YamlOptionError::new(format!(
                    "integer {width} too big to convert to 'int'"
                )));
            }
        }
        Ok(())
    }

    /// Resolves the effective emission plan for `value`.
    pub fn plan(&self, _value: &serde_json::Value) -> Result<YamlEmitPlan, YamlOptionError> {
        self.validate()?;
        let indent = effective_indent(self.indentation);
        let default_layout = indent == 2 && self.line_width.is_none() && !self.canonical;
        Ok(YamlEmitPlan {
            indent,
            line_width: self.line_width,
            canonical: self.canonical,
            header: self.header,
            default_layout,
        })
    }
}

/// libyaml resets `best_indent` outside `2..=9` to 2 (`Psych` passes the
/// option through, so `indentation: 0`, `1` and `10` all emit two spaces).
fn effective_indent(indentation: i64) -> u8 {
    if (2..=9).contains(&indentation) {
        indentation as u8
    } else {
        2
    }
}

/// A refused or invalid Psych representation option set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YamlOptionError {
    pub detail: String,
}

impl YamlOptionError {
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }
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
                filtered.line_width = Some(value.as_i64().ok_or_else(|| YamlOptionError {
                    detail: "line_width must be an Integer".to_owned(),
                })?);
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
