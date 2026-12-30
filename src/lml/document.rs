//! Native LML document graph.
//!
//! The graph mirrors `Lutaml::Lml::Document` and its 32 node classes with the
//! same JSON transfer field names and omission rules as the Ruby implementation:
//! absent values and model defaults are not emitted, and every list preserves
//! its source order. Node types are declared in the same field order as the
//! versioned JSON Schema (`schemas/lml/lml-document-1.0.0.schema.json`) so
//! serializing a graph yields deterministic, schema-shaped JSON.
//!
//! Source positions are carried on [`SourcePosition`] fields that are skipped
//! by every transfer; they exist for diagnostics and tooling only.

use crate::graph::SourceSpan;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::bounds::LmlSecurityBounds;

/// A source location attached to a positioned graph node.
///
/// `line` and `column` are one-based; `column` counts characters. `length`
/// is the byte length of the anchored token when the parser knows it. The
/// `offset`/`end_offset` and `end_line`/`end_column` fields carry the byte
/// range and full line/column range used by diagnostics and incremental
/// editing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcePosition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_offset: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_column: Option<usize>,
}

impl SourcePosition {
    /// The half-open byte range of the anchored token.
    pub fn byte_range(&self) -> Option<(usize, usize)> {
        let start = self.offset?;
        let end = self
            .end_offset
            .unwrap_or_else(|| start + self.length.unwrap_or(0));
        Some((start, end))
    }

    /// The neutral graph [`SourceSpan`] for this position.
    pub fn span(&self) -> Option<SourceSpan> {
        let (start_offset, end_offset) = self.byte_range()?;
        Some(SourceSpan::new(
            start_offset,
            end_offset,
            self.line.unwrap_or(1),
            self.column.unwrap_or(1),
            self.end_line.or(self.line).unwrap_or(1),
            self.end_column.or(self.column).unwrap_or(1),
        ))
    }

    /// Build a position from a neutral [`SourceSpan`].
    pub fn from_span(span: SourceSpan, file: Option<String>) -> Self {
        Self {
            file,
            line: Some(span.start_line),
            column: Some(span.start_column),
            length: Some(span.end_offset.saturating_sub(span.start_offset)),
            offset: Some(span.start_offset),
            end_offset: Some(span.end_offset),
            end_line: Some(span.end_line),
            end_column: Some(span.end_column),
        }
    }
}

/// A typed literal value: scalar, list, or map/reference.
///
/// The wrapper is transparent: it serializes to the underlying JSON value, so
/// `1` and `"1"`, `false` and `null`, `[]` and an absent value all stay
/// distinct through JSON, YAML, and XML transfers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LmlLiteral(pub Value);

impl LmlLiteral {
    pub fn null() -> Self {
        Self(Value::Null)
    }

    pub fn bool(value: bool) -> Self {
        Self(Value::Bool(value))
    }

    pub fn string(value: impl Into<String>) -> Self {
        Self(Value::String(value.into()))
    }

    pub fn integer(value: i64) -> Self {
        Self(Value::Number(value.into()))
    }

    pub fn number(value: serde_json::Number) -> Self {
        Self(Value::Number(value))
    }

    pub fn array(values: Vec<LmlLiteral>) -> Self {
        Self(Value::Array(values.into_iter().map(|v| v.0).collect()))
    }

    pub fn object(entries: Vec<(String, LmlLiteral)>) -> Self {
        let mut map = serde_json::Map::new();
        for (key, value) in entries {
            map.insert(key, value.0);
        }
        Self(Value::Object(map))
    }

    pub fn reference(path: impl Into<String>) -> Self {
        Self::object(vec![("reference".into(), Self::string(path))])
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }

    pub fn into_value(self) -> Value {
        self.0
    }

    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }

    pub fn as_str(&self) -> Option<&str> {
        self.0.as_str()
    }

    pub fn as_bool(&self) -> Option<bool> {
        self.0.as_bool()
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        self.0.as_array().map(Vec::as_slice)
    }

    pub fn as_object(&self) -> Option<&serde_json::Map<String, Value>> {
        self.0.as_object()
    }

    pub fn as_f64(&self) -> Option<f64> {
        self.0.as_f64()
    }

    pub fn as_i64(&self) -> Option<i64> {
        self.0.as_i64()
    }

    /// RS 3001 typed reference view: the path of a `reference` map literal
    /// (or the first element of a list of references).
    pub fn reference_path(&self) -> Option<&str> {
        let cargo = match &self.0 {
            Value::Array(items) => items.first()?,
            other => other,
        };
        let Value::Object(map) = cargo else {
            return None;
        };
        map.get("reference")
            .or_else(|| map.get("ref"))
            .and_then(Value::as_str)
    }

    /// Typed reference view of this literal, if it carries one.
    pub fn as_reference(&self) -> Option<LmlReference> {
        self.reference_path()
            .map(|path| LmlReference::new(path.to_string()))
    }

    /// The LML type name inferred for this literal by the Ruby parser
    /// (`String`, `Number`, `Float`, `Boolean`, `Null`, `String[]`, `Hash`,
    /// and so on).
    pub fn inferred_type(&self) -> String {
        match &self.0 {
            Value::Null => "Null".into(),
            Value::Bool(_) => "Boolean".into(),
            Value::String(_) => "String".into(),
            Value::Number(n) => {
                if n.is_f64() {
                    "Float".into()
                } else {
                    "Number".into()
                }
            }
            Value::Array(items) => {
                let element = items
                    .last()
                    .map(|value| Self(value.clone()).inferred_type())
                    .unwrap_or_else(|| "String".into());
                format!("{element}[]")
            }
            Value::Object(_) => "Hash".into(),
        }
    }
}

pub(crate) mod skip {
    use super::LmlLiteral;

    pub fn is_none<T>(value: &Option<T>) -> bool {
        value.is_none()
    }

    pub fn is_empty<T>(value: &[T]) -> bool {
        value.is_empty()
    }

    pub fn is_false(value: &bool) -> bool {
        !*value
    }

    pub fn is_empty_literal(value: &Option<LmlLiteral>) -> bool {
        value.is_none()
    }

    pub fn is_public_visibility(value: &String) -> bool {
        value.is_empty() || value == "public"
    }

    pub fn is_default_enum_keyword(value: &String) -> bool {
        value.is_empty() || value == "enumeration"
    }

    pub fn is_default_data_type_keyword(value: &String) -> bool {
        value.is_empty() || value == "dataType"
    }

    pub fn is_default_primitive_keyword(value: &String) -> bool {
        value.is_empty() || value == "primitive"
    }

    pub fn is_default_direction(value: &String) -> bool {
        value.is_empty() || value == "in"
    }

    pub fn default_public_visibility() -> String {
        "public".into()
    }

    pub fn default_enum_keyword() -> String {
        "enumeration".into()
    }

    pub fn default_data_type_keyword() -> String {
        "dataType".into()
    }

    pub fn default_primitive_keyword() -> String {
        "primitive".into()
    }

    pub fn default_direction() -> String {
        "in".into()
    }
}

/// Ordered string map used by `model_versions` (JSON object / YAML mapping).
pub mod string_map {
    use serde::de::{MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserializer, Serializer};
    use std::fmt;

    pub fn serialize<S: Serializer>(
        entries: &Vec<(String, String)>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(entries.len()))?;
        for (key, value) in entries {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<(String, String)>, D::Error> {
        struct OrderedMapVisitor;

        impl<'de> Visitor<'de> for OrderedMapVisitor {
            type Value = Vec<(String, String)>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map of model names to version strings")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some((key, value)) = access.next_entry::<String, String>()? {
                    entries.push((key, value));
                }
                Ok(entries)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(Vec::new())
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(Vec::new())
            }
        }

        deserializer.deserialize_map(OrderedMapVisitor)
    }
}

/// A typed reference value (`ref:(path)` / `reference:(path)`), the native
/// counterpart of `Lutaml::Lml::Reference`.
///
/// On the wire the reference stays a map literal (`{"reference": path}`) so
/// the transfer shape is unchanged; this type is the typed domain view built
/// at the accessor boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LmlReference {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl LmlReference {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: Some(path.into()),
        }
    }

    pub fn path(&self) -> &str {
        self.path.as_deref().unwrap_or("")
    }

    /// The dotted segments of the reference path.
    pub fn segments(&self) -> Vec<&str> {
        self.path().split('.').collect()
    }

    /// The transfer literal form of this reference.
    pub fn to_literal(&self) -> LmlLiteral {
        LmlLiteral::reference(self.path())
    }
}

impl std::fmt::Display for LmlReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.path())
    }
}

/// A document's model-version map: `models <name> version "x"` headers.
pub type ModelVersions = Vec<(String, String)>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlDocument {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub lml_version: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub groups: Vec<LmlGroup>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub fidelity: Option<LmlFidelity>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub fontname: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub comments: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub classes: Vec<LmlUmlClass>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub data_types: Vec<LmlDataType>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub enums: Vec<LmlEnum>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub packages: Vec<LmlPackage>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub namespaces: Vec<LmlNamespace>,
    #[serde(
        default,
        skip_serializing_if = "skip::is_empty",
        serialize_with = "string_map::serialize",
        deserialize_with = "string_map::deserialize"
    )]
    pub model_versions: ModelVersions,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub serialization_mappings: Vec<LmlSerializationMapping>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub primitives: Vec<LmlPrimitiveType>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub associations: Vec<LmlAssociation>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub diagrams: Vec<LmlDiagram>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub instance: Option<Box<LmlInstance>>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub requires: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub include_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub instances: Option<LmlInstanceCollection>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub grammars: Vec<LmlGrammarDeclaration>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub profiles: Vec<LmlProfile>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub view_imports: Vec<LmlViewImport>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub show_filter: Option<LmlViewFilter>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub hide_filter: Option<LmlViewFilter>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

impl LmlDocument {
    pub fn version_for(&self, name: &str) -> Option<&str> {
        self.model_versions
            .iter()
            .find(|(model, _)| model == name)
            .map(|(_, version)| version.as_str())
    }

    /// Every class-like entity on the document, including package members.
    pub fn all_class_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for class in &self.classes {
            names.push(class.name.clone().unwrap_or_default());
        }
        collect_package_class_names(&self.packages, &mut names);
        names
    }
}

fn collect_package_class_names(packages: &[LmlPackage], names: &mut Vec<String>) {
    for package in packages {
        for class in &package.classes {
            names.push(class.name.clone().unwrap_or_default());
        }
        collect_package_class_names(&package.packages, names);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlGroup {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub values: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub groups: Vec<LmlGroup>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlFidelity {
    #[serde(rename = "hideMembers", default, skip_serializing_if = "skip::is_none")]
    pub hide_members: Option<bool>,
    #[serde(
        rename = "hideOtherClasses",
        default,
        skip_serializing_if = "skip::is_none"
    )]
    pub hide_other_classes: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlUmlClass {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub comments: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_abstract: bool,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub nested_classifier: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub attributes: Vec<LmlAttribute>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub modifier: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub constraints: Vec<LmlConstraint>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub operations: Vec<LmlOperation>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub data_types: Vec<LmlDataType>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub associations: Vec<LmlAssociation>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub wire_mappings: Vec<LmlMapping>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub string_formats: Vec<LmlStringFormat>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub derived_fields: Vec<LmlDerivedField>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub serialization_mappings: Vec<LmlSerializationMapping>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub xml_namespace: Option<LmlNamespace>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub parent_class: Option<String>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

impl LmlUmlClass {
    /// The class name as written, or the empty string when absent.
    pub fn name_str(&self) -> &str {
        self.name.as_deref().unwrap_or("")
    }

    pub fn parent(&self) -> Option<&str> {
        self.parent_class
            .as_deref()
            .filter(|p| !p.is_empty())
            .or_else(|| self.r#type.as_deref().filter(|p| !p.is_empty()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlAttribute {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub contain: Option<String>,
    #[serde(rename = "static", default, skip_serializing_if = "skip::is_none")]
    pub static_: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub cardinality: Option<LmlCardinality>,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub literal: bool,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_derived: bool,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_static: bool,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_read_only: bool,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub association: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub default: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub value_set: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub xml_role: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub properties: Vec<LmlAttribute>,
    #[serde(default, skip_serializing_if = "skip::is_empty_literal")]
    pub value: Option<LmlLiteral>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub attributes: Vec<LmlAttribute>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub extended: Option<bool>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub instances: Vec<LmlInstance>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
    /// Span of the assigned value expression on instance assignments.
    #[serde(skip)]
    pub value_position: Option<SourcePosition>,
    /// Span of the full instance assignment statement (`name = value`).
    #[serde(skip)]
    pub statement_position: Option<SourcePosition>,
}

impl LmlAttribute {
    pub fn name_str(&self) -> &str {
        self.name.as_deref().unwrap_or("")
    }

    pub fn type_str(&self) -> &str {
        self.r#type.as_deref().unwrap_or("")
    }

    pub fn reference(&self) -> Option<&str> {
        self.value.as_ref().and_then(LmlLiteral::reference_path)
    }

    /// The typed reference node carried by this value, if any.
    pub fn typed_reference(&self) -> Option<LmlReference> {
        self.value.as_ref().and_then(LmlLiteral::as_reference)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlCardinality {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub min: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub max: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlInstance {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub isa: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub attributes: Vec<LmlAttribute>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub instance: Option<Box<LmlInstance>>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub template: Vec<LmlAttribute>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub parent: Option<String>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlInstanceCollection {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub instances: Vec<LmlInstance>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub imports: Vec<LmlInstancesImport>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub exports: Vec<LmlInstancesExport>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub collections: Vec<LmlCollection>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlInstancesImport {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub format_type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub attributes: Vec<LmlAttribute>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlInstancesExport {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub format_type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub attributes: Vec<LmlAttribute>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlCollection {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub includes: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub validations: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlGrammarDeclaration {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub rule: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub put: Vec<String>,
    /// Declarative parsing and traversal security bounds; omitted from
    /// transfers while equal to the documented conservative defaults.
    #[serde(default, skip_serializing_if = "LmlSecurityBounds::is_default")]
    pub bounds: LmlSecurityBounds,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

impl LmlGrammarDeclaration {
    /// The effective security bounds of this grammar declaration.
    pub fn security_bounds(&self) -> &LmlSecurityBounds {
        &self.bounds
    }

    /// The declared bindings as `(grammar rule, class name)` pairs.
    pub fn rule_bindings(&self) -> Vec<(String, String)> {
        self.rule
            .iter()
            .filter_map(|line| {
                let (left, right) = line.split_once("->")?;
                Some((left.trim().to_string(), right.trim().to_string()))
            })
            .collect()
    }

    /// The writer's emission templates as `(attribute, template)` pairs.
    pub fn put_templates(&self) -> Vec<(String, String)> {
        self.put
            .iter()
            .filter_map(|line| {
                let stripped = line.trim();
                let (key, template) = stripped.split_once(char::is_whitespace)?;
                let template = template.trim();
                if template.is_empty() {
                    return None;
                }
                Some((key.to_string(), unquote_template(template)))
            })
            .collect()
    }
}

fn unquote_template(template: &str) -> String {
    let text = template.trim();
    let inner = text
        .strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or(text);
    inner
        .replace("\\n", "\n")
        .replace("\\t", "\t")
        .replace("\\\"", "\"")
}

/// A document profile: `profile <name> { … }`.
///
/// A profile declares the projections the model offers
/// (Selagraph Extension 3, *Declaring a projection*). The document graph
/// keeps the profile name and its projection declarations in source order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlProfile {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub projections: Vec<LmlProjection>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

/// A projection declaration of a document profile:
/// `projection <name> { target: "<target>" }`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlProjection {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub target: Option<String>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlViewImport {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlViewFilter {
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub entity_names: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlNamespace {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub prefix: Option<String>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlEnum {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(
        default = "skip::default_enum_keyword",
        skip_serializing_if = "skip::is_default_enum_keyword"
    )]
    pub keyword: String,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_abstract: bool,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub attributes: Vec<LmlAttribute>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub modifier: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub member_fields: Vec<LmlMemberField>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub from_table_name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub from_table_artifact: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub operations: Vec<LmlOperation>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub values: Vec<LmlValue>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlMemberField {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlValue {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlDataType {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub wire_mappings: Vec<LmlMapping>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub derived_fields: Vec<LmlDerivedField>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub serialization_mappings: Vec<LmlSerializationMapping>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(
        default = "skip::default_data_type_keyword",
        skip_serializing_if = "skip::is_default_data_type_keyword"
    )]
    pub keyword: String,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_abstract: bool,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub nested_classifier: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub attributes: Vec<LmlAttribute>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub modifier: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub constraints: Vec<LmlConstraint>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub operations: Vec<LmlOperation>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub data_types: Vec<LmlDataType>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub associations: Vec<LmlAssociation>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlPrimitiveType {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(
        default = "skip::default_primitive_keyword",
        skip_serializing_if = "skip::is_default_primitive_keyword"
    )]
    pub keyword: String,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_abstract: bool,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub attributes: Vec<LmlAttribute>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub operations: Vec<LmlOperation>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub associations: Vec<LmlAssociation>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlPackage {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub keyword: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub contents: Vec<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub classes: Vec<LmlUmlClass>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub enums: Vec<LmlEnum>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub data_types: Vec<LmlDataType>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub packages: Vec<LmlPackage>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub diagrams: Vec<LmlDiagram>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub default_string_formats: Vec<LmlStringFormat>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlConstraint {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub keyword: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub weight: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub status: Option<String>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlOperation {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub keyword: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub return_type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub parameter_type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_static: bool,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub is_abstract: bool,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub owned_parameter: Vec<LmlOperationParameter>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlOperationParameter {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
    #[serde(
        default = "skip::default_direction",
        skip_serializing_if = "skip::is_default_direction"
    )]
    pub direction: String,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub default: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlAssociation {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub keyword: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub owner_end: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub owner_end_attribute_name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub owner_end_cardinality: Option<LmlCardinality>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub owner_end_type: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub member_end: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub member_end_attribute_name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub member_end_cardinality: Option<LmlCardinality>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub member_end_type: Option<String>,
    #[serde(rename = "static", default, skip_serializing_if = "skip::is_none")]
    pub static_: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub action: Option<LmlAction>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlAction {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub verb: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub direction: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlMapping {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub wire: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub to: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlSerializationMapping {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub element_name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub namespace_ref: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_false")]
    pub mixed_content: bool,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub rules: Vec<LmlMappingRule>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

/// The missing-value mapping declared on one mapping rule
/// (`value_map: { from: { … }, to: { … } }`). Keys and values are the
/// missing-value categories `nil`, `empty` and `omitted`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlValueMap {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub from: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub to: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlMappingRule {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub wire: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub value_map: Option<LmlValueMap>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlStringFormat {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub artifact: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub root: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlDerivedField {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub r#type: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LmlDiagram {
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub definition: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub keyword: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_empty")]
    pub stereotype: Vec<String>,
    #[serde(
        default = "skip::default_public_visibility",
        skip_serializing_if = "skip::is_public_visibility"
    )]
    pub visibility: String,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub package_id: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub package_name: Option<String>,
    #[serde(default, skip_serializing_if = "skip::is_none")]
    pub diagram_type: Option<String>,
    #[serde(skip)]
    pub position: Option<SourcePosition>,
}

impl LmlDocument {
    /// Apply the Ruby `strip` view used by the transfer specs: drop nil values
    /// and model defaults so graphs can be compared semantically. Literal
    /// payloads such as `[]` and `{}` are retained.
    pub fn semantic_value(&self) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        strip_defaults(&mut value);
        value
    }
}

fn strip_defaults(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            for key in keys {
                let is_default = match (key.as_str(), map.get(&key)) {
                    ("visibility", Some(Value::String(s))) => s == "public",
                    (
                        "literal" | "is_derived" | "is_static" | "is_read_only" | "is_abstract"
                        | "mixed_content",
                        Some(Value::Bool(false)),
                    ) => true,
                    ("keyword", Some(Value::String(s))) => {
                        s == "enumeration" || s == "dataType" || s == "primitive"
                    }
                    ("direction", Some(Value::String(s))) => s == "in",
                    _ => false,
                };
                if is_default {
                    map.remove(&key);
                    continue;
                }
                if let Some(child) = map.get_mut(&key) {
                    strip_defaults(child);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_defaults(item);
            }
        }
        _ => {}
    }
}

impl LmlDocument {
    /// Parse LML source text into a document graph.
    pub fn parse(input: &str) -> super::error::LmlResult<Self> {
        super::parse::parse_lml(input)
    }

    /// Alias for [`LmlDocument::parse`].
    pub fn from_lml(input: &str) -> super::error::LmlResult<Self> {
        Self::parse(input)
    }

    /// Parse LML source text from a file path.
    pub fn from_file(path: impl AsRef<std::path::Path>) -> super::error::LmlResult<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|error| {
            super::error::LmlError::io(format!("cannot read {}: {error}", path.display()))
        })?;
        Self::parse(&text)
    }

    /// Parse a JSON transfer document.
    pub fn from_json(input: &str) -> super::error::LmlResult<Self> {
        super::transfer::from_json(input)
    }

    /// Parse a YAML transfer document.
    pub fn from_yaml(input: &str) -> super::error::LmlResult<Self> {
        super::transfer::from_yaml(input)
    }

    /// Parse an XML transfer document.
    pub fn from_xml(input: &str) -> super::error::LmlResult<Self> {
        super::transfer::from_xml(input)
    }

    /// Render the deterministic JSON transfer document.
    pub fn to_json(&self) -> super::error::LmlResult<String> {
        super::transfer::to_json(self)
    }

    /// Render the YAML transfer document.
    pub fn to_yaml(&self) -> super::error::LmlResult<String> {
        super::transfer::to_yaml(self)
    }

    /// Render the XML transfer document with the preferred `lml` prefix.
    pub fn to_xml(&self) -> super::error::LmlResult<String> {
        super::transfer::to_xml(self)
    }

    /// Render the XML transfer document with an explicit prefix control.
    pub fn to_xml_with_prefix(&self, prefix: Option<&str>) -> super::error::LmlResult<String> {
        super::transfer::to_xml_with_prefix(self, prefix)
    }

    /// Render the canonical LML text form.
    pub fn to_lml(&self) -> String {
        super::formatter::format_canonical(self)
    }

    /// Alias for [`LmlDocument::to_lml`].
    pub fn canonical(&self) -> String {
        self.to_lml()
    }

    /// Alias for [`LmlDocument::to_lml`].
    pub fn to_canonical(&self) -> String {
        self.to_lml()
    }

    /// Validate this document against the given security bounds before
    /// runtime compilation or materialization.
    pub fn validate_bounds(&self, bounds: &LmlSecurityBounds) -> super::error::LmlResult<()> {
        bounds.validate_document(self)
    }
}

impl From<Value> for LmlLiteral {
    fn from(value: Value) -> Self {
        Self(value)
    }
}

impl From<&str> for LmlLiteral {
    fn from(value: &str) -> Self {
        Self::string(value)
    }
}

impl From<String> for LmlLiteral {
    fn from(value: String) -> Self {
        Self::string(value)
    }
}

impl From<bool> for LmlLiteral {
    fn from(value: bool) -> Self {
        Self::bool(value)
    }
}

impl From<i64> for LmlLiteral {
    fn from(value: i64) -> Self {
        Self::integer(value)
    }
}
