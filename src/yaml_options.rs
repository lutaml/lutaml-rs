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
//! Psych block emitter. Non-default layouts keep those Psych scalar styles
//! and are re-emitted through yeptris `EmitOptions` (`indent`,
//! `line_width`, `explicit_document_start`). Psych options that
//! need an emitter capability yeptris does not provide refuse with the
//! named `format.yaml.representation-options` clause:
//!
//! * `canonical`: Psych's libyaml canonical form (explicit `?`/`:` keys and
//!   typed tags), which differs from yeptris's fixed flow canonical form;
//! * `line_width` on a document whose strings cross the width: YAMLTree
//!   selects its folded scalar style (a folded `>-` block, or a
//!   double-quoted fallback), and yeptris does not emit folded block
//!   scalars;
//! * re-emission of a chomped literal block that needs an explicit
//!   indentation indicator (first content line starts with a space and the
//!   string has no trailing newline): Psych writes `|2-` while yeptris
//!   writes the indicator after the chomping mark (`|-2`).
//!
//! `header` is supported: Psych emits `%YAML 1.1` before the document,
//! and yeptris has no version-directive option, so the directive is
//! prefixed to the yeptris-emitted document. Ruby's Hash and TOML adapters
//! accept and ignore option arguments (`to_hash(_options = {})`,
//! `to_toml(*)`), so there is no portable option surface for them.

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
/// Generated YAML codecs pass these primitives to the shared
/// `yaml_psych_dump_with_options` runtime: `default_layout` selects the
/// byte-stable Psych default emitter directly, otherwise the Psych-styled
/// document is re-emitted through yeptris with `indent`, `line_width` and
/// `explicit_document_start(true)`. `header` prefixes the `%YAML 1.1`
/// directive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct YamlEmitPlan {
    /// Effective libyaml `best_indent` (`2..=9`; out-of-range values reset
    /// to 2 exactly as libyaml does).
    pub indent: u8,
    /// Effective libyaml `best_width`: `-1` means unlimited, otherwise the
    /// column count (80 is the default and the libyaml clamp for widths at
    /// or below twice the indent).
    pub line_width: i64,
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
    /// width above the C `int` range is a Ruby `RangeError`. `canonical`
    /// refuses with the named representation-options clause because yeptris
    /// has no libyaml canonical emitter. `indentation` out of libyaml's
    /// `2..=9` range is reset to 2 (Psych's behavior), not refused.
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
        if self.canonical {
            return Err(YamlOptionError::new(
                "canonical: Psych's libyaml canonical form is not emitted by yeptris",
            ));
        }
        Ok(())
    }

    /// Resolves the effective emission plan for `value`.
    pub fn plan(&self, value: &serde_json::Value) -> Result<YamlEmitPlan, YamlOptionError> {
        self.validate()?;
        if let Some(width) = self.line_width.filter(|width| *width >= 0) {
            if let Some(length) = folded_style_trigger(value, width) {
                return Err(YamlOptionError::new(format!(
                    "line_width {width}: a {length}-character string needs Psych's folded-block scalar style, which yeptris does not emit"
                )));
            }
        }
        let indent = effective_indent(self.indentation);
        let line_width = match self.line_width {
            None => 80,
            Some(-1) => -1,
            Some(width) if width <= 2 * i64::from(indent) => 80,
            Some(width) => width,
        };
        let default_layout = indent == 2 && line_width == 80;
        if !default_layout {
            if let Some(length) = literal_indicator_trigger(value) {
                return Err(YamlOptionError::new(format!(
                    "re-emitting a {length}-character multiline string would need an explicit literal indentation indicator: Psych writes `|2-`, yeptris writes `|-2`"
                )));
            }
        }
        Ok(YamlEmitPlan {
            indent,
            line_width,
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

/// Ruby's `\n(?!\Z)`: a newline not at end of string and not the single
/// final newline (`Psych::Visitors::YAMLTree#visit_String` selects a literal
/// block for such strings before considering `line_width`).
fn yaml_tree_interior_newline(text: &str) -> bool {
    let bytes = text.as_bytes();
    let ends_at_or_before_final_newline = |position: usize| {
        position == bytes.len() || (bytes.last() == Some(&b'\n') && position + 1 == bytes.len())
    };
    bytes
        .iter()
        .enumerate()
        .any(|(index, byte)| *byte == b'\n' && !ends_at_or_before_final_newline(index + 1))
}

/// The length of the first string that Psych's YAMLTree would route to its
/// folded scalar style for this `line_width`.
///
/// YAMLTree checks `binary?`, interior newlines (literal), `<<` (tagged
/// single-quoted) and the single-letter booleans `y`/`Y`/`n`/`N`
/// (double-quoted) before `@line_width && string.length > @line_width`.
/// Keys are visited as strings too, so object keys participate.
fn folded_style_trigger(value: &serde_json::Value, width: i64) -> Option<usize> {
    fn check(text: &str, width: i64) -> Option<usize> {
        if yaml_tree_interior_newline(text) || text == "<<" || matches!(text, "y" | "Y" | "n" | "N")
        {
            return None;
        }
        let length = text.chars().count();
        (length as i64 > width).then_some(length)
    }
    match value {
        serde_json::Value::String(text) => check(text, width),
        serde_json::Value::Array(items) => items
            .iter()
            .find_map(|item| folded_style_trigger(item, width)),
        serde_json::Value::Object(map) => map.iter().find_map(|(key, item)| {
            check(key, width).or_else(|| folded_style_trigger(item, width))
        }),
        _ => None,
    }
}

/// The length of the first multiline string the Psych-compatible block
/// emitter renders as a chomped literal block with an explicit `2`
/// indentation indicator (`yaml_literal_allowed` plus a first line that
/// starts with a space in `src/codecs/yaml_runtime.rs.txt`).
fn literal_indicator_trigger(value: &serde_json::Value) -> Option<usize> {
    fn check(text: &str) -> Option<usize> {
        if !text.contains('\n') {
            return None;
        }
        for c in text.chars() {
            if c != '\n'
                && (c == '\r'
                    || c == '\t'
                    || c < ' '
                    || c == '\u{7f}'
                    || ('\u{80}'..='\u{9f}').contains(&c))
            {
                return None;
            }
        }
        let trailing = text.chars().rev().take_while(|c| *c == '\n').count();
        if trailing > 1 {
            return None;
        }
        let body = if trailing == 1 {
            &text[..text.len() - 1]
        } else {
            text
        };
        if !body.contains('\n') {
            return None;
        }
        if body
            .split('\n')
            .any(|line| line.ends_with(' ') || line.ends_with('\t'))
        {
            return None;
        }
        let first_line = body.split('\n').next().unwrap_or("");
        // A keep-chomped literal (`|2`) has no chomping mark, so yeptris's
        // indicator order (`|4`) matches Psych; only the chomped `|2-`
        // header differs (`|-2` from yeptris).
        if trailing == 0 && first_line.starts_with(' ') {
            Some(text.chars().count())
        } else {
            None
        }
    }
    match value {
        serde_json::Value::String(text) => check(text),
        serde_json::Value::Array(items) => items.iter().find_map(literal_indicator_trigger),
        serde_json::Value::Object(map) => map.values().find_map(literal_indicator_trigger),
        _ => None,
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
