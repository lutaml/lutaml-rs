//! LML instance executor: Ruby `Lutaml::Lml::Executor.run` parity.
//!
//! The executor orchestrates instance data I/O over a compiled LML runtime:
//!
//! 1. **Imports** — every `import { ... }` in the document's `instances`
//!    block is dispatched to a format adapter (`csv`, `xml`); unknown
//!    formats refuse with the adapter-not-found error. Each adapter reads
//!    the external file and hydrates compiled-class instances through the
//!    runtime's executable codecs.
//! 2. **Collection validation** — every `collection { validation {
//!    condition "..." } }` is evaluated against the imported instances with
//!    the Ruby `ConditionEvaluator` grammar (`count OP N`, `all? { |i| ... }`,
//!    `any? { |i| ... }`). Failures are collected as
//!    `Validation failed: <reason>` strings; they never abort imports or
//!    exports.
//! 3. **Exports** — every `export { format ... { ... } }` writes the
//!    imported instances through `csv` or `xml`.
//!
//! The adapters mirror `Lutaml::Lml::Executor::{CsvAdapter, XmlAdapter}`:
//! missing files, missing `map_to` attributes, and empty instance lists are
//! no-ops; CSV maps columns from the import attributes (including a nested
//! `columns { ... }` block); XML selects record elements with the `where`
//! XPath subset (default `/*/*`) and delegates each element to the compiled
//! class's XML codec; exports default the XML root to `<ClassName>s` and
//! honour `root` / `indent` / `encoding`.

use super::document::{LmlAttribute, LmlCollection, LmlInstancesExport, LmlInstancesImport};
use super::error::{LmlError, LmlResult};
use super::executable::{ModelInstance, ModelValue};
use super::runtime::LmlRuntime;
use std::collections::BTreeMap;
use std::path::Path;

/// The result of running the executor: hydrated instances plus validation
/// errors collected from every collection block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecutionResult {
    pub instances: Vec<ModelInstance>,
    pub errors: Vec<String>,
}

impl ExecutionResult {
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

/// The built-in adapter format names, in registry order.
pub const BUILTIN_FORMATS: &[&str] = &["csv", "xml"];

impl LmlRuntime {
    /// Run the instance executor over this runtime's document (`imports`,
    /// `collections`, `exports`). Equivalent to Ruby
    /// `Lutaml::Lml::Executor.run(doc, compiled:)`.
    pub fn run_executor(&self) -> LmlResult<ExecutionResult> {
        run_executor(self)
    }
}

/// Run the LML executor for `runtime`.
pub fn run_executor(runtime: &LmlRuntime) -> LmlResult<ExecutionResult> {
    let Some(instances) = runtime.document().instances.as_ref() else {
        return Ok(ExecutionResult::default());
    };
    let mut imported = Vec::new();
    for import in &instances.imports {
        imported.extend(import_one(runtime, import)?);
    }
    let mut errors = Vec::new();
    for collection in &instances.collections {
        errors.extend(evaluate_collection(collection, &imported));
    }
    for export in &instances.exports {
        export_one(runtime, export, &imported)?;
    }
    Ok(ExecutionResult {
        instances: imported,
        errors,
    })
}

fn adapter_not_found(format: &str) -> LmlError {
    LmlError::invalid(format!("No adapter registered for format '{format}'"))
}

fn import_one(runtime: &LmlRuntime, import: &LmlInstancesImport) -> LmlResult<Vec<ModelInstance>> {
    let format = import.format_type.as_deref().unwrap_or("");
    match format {
        "csv" => import_csv(runtime, import),
        "xml" => import_xml(runtime, import),
        other => Err(adapter_not_found(other)),
    }
}

fn export_one(
    runtime: &LmlRuntime,
    export: &LmlInstancesExport,
    instances: &[ModelInstance],
) -> LmlResult<()> {
    let format = export.format_type.as_deref().unwrap_or("");
    match format {
        "csv" => export_csv(runtime, export, instances),
        "xml" => export_xml(runtime, export, instances),
        other => Err(adapter_not_found(other)),
    }
}

// ---------------------------------------------------------------------------
// Attribute helpers (mirroring Executor::AdapterHelpers)
// ---------------------------------------------------------------------------

fn find_attribute<'a>(attributes: &'a [LmlAttribute], name: &str) -> Option<&'a LmlAttribute> {
    attributes
        .iter()
        .find(|attribute| attribute.name_str() == name)
}

fn attribute_value(attributes: &[LmlAttribute], name: &str) -> Option<String> {
    find_attribute(attributes, name).map(lml_attribute_string)
}

fn lml_attribute_string(attribute: &LmlAttribute) -> String {
    match &attribute.value {
        Some(value) => literal_string(value),
        None => String::new(),
    }
}

fn literal_string(literal: &super::document::LmlLiteral) -> String {
    json_value_string(literal.as_value())
}

fn json_value_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Bool(flag) => flag.to_string(),
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The `map_to` class name of an import definition.
fn resolve_target_class(attributes: &[LmlAttribute]) -> Option<String> {
    attribute_value(attributes, "map_to").filter(|name| !name.is_empty())
}

/// Flatten `columns { ... }` blocks and its map-literal form into top-level
/// column mappings.
fn import_mappings(attributes: &[LmlAttribute]) -> Vec<(String, String)> {
    let mut mappings = Vec::new();
    for attribute in attributes {
        let name = attribute.name_str();
        if name == "map_to" {
            continue;
        }
        if name == "columns" {
            for property in &attribute.properties {
                let key = property.name_str();
                if !key.is_empty() {
                    mappings.push((key.to_string(), lml_attribute_string(property)));
                }
            }
            if let Some(value) = attribute
                .value
                .as_ref()
                .and_then(|literal| literal.as_value().as_object())
            {
                for (key, entry) in value {
                    if !key.is_empty() {
                        mappings.push((key.clone(), json_value_string(entry)));
                    }
                }
            }
        } else if !name.is_empty() {
            mappings.push((name.to_string(), lml_attribute_string(attribute)));
        }
    }
    mappings
}

// ---------------------------------------------------------------------------
// CSV adapter
// ---------------------------------------------------------------------------

fn import_csv(runtime: &LmlRuntime, import: &LmlInstancesImport) -> LmlResult<Vec<ModelInstance>> {
    let Some(file) = import.file.as_deref().filter(|file| !file.is_empty()) else {
        return Ok(Vec::new());
    };
    if import.attributes.is_empty() {
        return Ok(Vec::new());
    }
    let Some(class_name) = resolve_target_class(&import.attributes) else {
        return Ok(Vec::new());
    };
    let Ok(codec) = runtime.codec(&class_name) else {
        return Ok(Vec::new());
    };
    let mappings = import_mappings(&import.attributes);
    if mappings.is_empty() {
        return Ok(Vec::new());
    }
    if !Path::new(file).exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(file)
        .map_err(|error| LmlError::io(format!("cannot read CSV import {file}: {error}")))?;
    let rows = parse_csv(&text)?;
    let Some((headers, data)) = rows.split_first() else {
        return Ok(Vec::new());
    };
    let mut instances = Vec::with_capacity(data.len());
    for row in data {
        let mut map = BTreeMap::new();
        for (attribute, column) in &mappings {
            let value = headers
                .iter()
                .position(|header| header == column)
                .and_then(|index| row.get(index))
                .cloned();
            match value {
                Some(value) => {
                    map.insert(attribute.clone(), ModelValue::string(value));
                }
                None => {
                    map.insert(attribute.clone(), ModelValue::Null);
                }
            }
        }
        let instance = codec
            .from_map(&map)
            .map_err(|error| LmlError::invalid(format!("CSV import row: {error}")))?;
        instances.push(instance);
    }
    Ok(instances)
}

fn export_csv(
    runtime: &LmlRuntime,
    export: &LmlInstancesExport,
    instances: &[ModelInstance],
) -> LmlResult<()> {
    if instances.is_empty() {
        return Ok(());
    }
    let Some(path) = attribute_value(&export.attributes, "file").filter(|p| !p.is_empty()) else {
        return Ok(());
    };
    let class_name = instances[0].class_name().to_string();
    let Ok(codec) = runtime.codec(&class_name) else {
        return Ok(());
    };
    let fields = codec.attribute_names();
    let mut rows = Vec::with_capacity(instances.len() + 1);
    rows.push(fields.clone());
    for instance in instances {
        rows.push(
            fields
                .iter()
                .map(|field| instance.get(field).map(csv_cell_value).unwrap_or_default())
                .collect(),
        );
    }
    let text = write_csv(&rows);
    std::fs::write(&path, text)
        .map_err(|error| LmlError::io(format!("cannot write CSV export {path}: {error}")))
}

fn csv_cell_value(value: &ModelValue) -> String {
    match value {
        ModelValue::Null => String::new(),
        ModelValue::Bool(flag) => flag.to_string(),
        ModelValue::Text { value, .. } | ModelValue::Number(value) => value.clone(),
        ModelValue::List(_) | ModelValue::Map(_) | ModelValue::Instance(_) => {
            value.to_neutral().to_json_string()
        }
    }
}

/// RFC 4180 CSV reader matching Ruby `CSV.read(path, headers: true)` for the
/// adapter's needs: quoted fields, doubled quotes, embedded commas and
/// newlines, CRLF/LF line endings, and a trailing blank line ignored.
pub fn parse_csv(input: &str) -> LmlResult<Vec<Vec<String>>> {
    let chars: Vec<char> = input.chars().collect();
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_field = false;
    let mut in_quotes = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_quotes {
            if ch == '"' {
                if chars.get(i + 1) == Some(&'"') {
                    field.push('"');
                    i += 2;
                    continue;
                }
                in_quotes = false;
                i += 1;
                continue;
            }
            field.push(ch);
            i += 1;
            continue;
        }
        match ch {
            '"' if !in_field && field.is_empty() => {
                in_quotes = true;
                in_field = true;
                i += 1;
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                in_field = false;
                i += 1;
            }
            '\r' | '\n' => {
                if ch == '\r' && chars.get(i + 1) == Some(&'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
                if in_field || !field.is_empty() || !row.is_empty() {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                    in_field = false;
                }
            }
            other => {
                field.push(other);
                in_field = true;
                i += 1;
            }
        }
    }
    if in_quotes {
        return Err(LmlError::invalid("CSV import: unterminated quoted field"));
    }
    if in_field || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    // Ruby CSV skips completely empty trailing lines (handled above) and
    // treats a single empty line as no data.
    Ok(rows)
}

/// RFC 4180 CSV writer matching Ruby `CSV.generate` for scalar cells.
pub fn write_csv(rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            if cell.contains([',', '"', '\n', '\r']) {
                out.push('"');
                for ch in cell.chars() {
                    if ch == '"' {
                        out.push('"');
                    }
                    out.push(ch);
                }
                out.push('"');
            } else {
                out.push_str(cell);
            }
        }
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------------------
// XML adapter
// ---------------------------------------------------------------------------

fn import_xml(runtime: &LmlRuntime, import: &LmlInstancesImport) -> LmlResult<Vec<ModelInstance>> {
    let Some(file) = import.file.as_deref().filter(|file| !file.is_empty()) else {
        return Ok(Vec::new());
    };
    if import.attributes.is_empty() {
        return Ok(Vec::new());
    }
    let Some(class_name) = resolve_target_class(&import.attributes) else {
        return Ok(Vec::new());
    };
    let Ok(codec) = runtime.codec(&class_name) else {
        return Ok(Vec::new());
    };
    if !Path::new(file).exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(file)
        .map_err(|error| LmlError::io(format!("cannot read XML import {file}: {error}")))?;
    let rows = parse_xml_rows(&text)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let selector = attribute_value(&import.attributes, "where")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/*/*".to_string());
    let selected = select_xml_elements(&rows, &selector);
    let mut instances = Vec::with_capacity(selected.len());
    for ordinal in selected {
        let mut spec = xml_row_spec(&rows, ordinal);
        let expected_root = codec.xml_root_name();
        rename_import_root(&mut spec.name, expected_root.as_deref());
        let document = moxml::document::Document::build(spec)
            .map_err(|error| LmlError::invalid(format!("XML import record: {error}")))?;
        let record = document
            .to_xml()
            .map_err(|error| LmlError::invalid(format!("XML import record: {error}")))?;
        let instance = codec.from_xml(&record).map_err(|error| {
            LmlError::invalid(format!("XML import record for {class_name}: {error}"))
        })?;
        instances.push(instance);
    }
    Ok(instances)
}

fn export_xml(
    runtime: &LmlRuntime,
    export: &LmlInstancesExport,
    instances: &[ModelInstance],
) -> LmlResult<()> {
    if instances.is_empty() {
        return Ok(());
    }
    let Some(path) = attribute_value(&export.attributes, "file").filter(|p| !p.is_empty()) else {
        return Ok(());
    };
    let class_name = instances[0].class_name().to_string();
    let Ok(codec) = runtime.codec(&class_name) else {
        return Ok(());
    };
    let root_name = attribute_value(&export.attributes, "root")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{class_name}s"));
    let indent = attribute_value(&export.attributes, "indent").as_deref() != Some("false");
    let mut root = moxml::document::ElementSpec::new(moxml::document::QName::local(&root_name));
    for instance in instances {
        let record = codec
            .to_xml(instance)
            .map_err(|error| LmlError::invalid(format!("XML export record: {error}")))?;
        let rows = parse_xml_rows(&record)?;
        if rows.is_empty() {
            continue;
        }
        let spec = xml_row_spec(&rows, 0);
        root.content
            .push(moxml::document::ContentSpec::Element(spec));
    }
    let document = moxml::document::Document::build(root)
        .map_err(|error| LmlError::invalid(format!("XML export document: {error}")))?;
    let options = moxml::document::SerializeOptions {
        indent: if indent { Some(2) } else { None },
        ..Default::default()
    };
    let text = document
        .to_xml_with(&options)
        .map_err(|error| LmlError::invalid(format!("XML export document: {error}")))?;
    std::fs::write(&path, text)
        .map_err(|error| LmlError::io(format!("cannot write XML export {path}: {error}")))
}

fn parse_xml_rows(input: &str) -> LmlResult<Vec<moxml::document::ElementRow>> {
    let document = moxml::document::Document::parse_with(
        input.as_bytes(),
        &moxml::document::ParserPolicy::default(),
    )
    .map_err(|error| LmlError::invalid(format!("invalid XML: {error}")))?;
    Ok(document.element_rows())
}

fn rename_import_root(name: &mut moxml::document::QName, expected: Option<&str>) {
    let Some(expected) = expected else {
        return;
    };
    let local = expected
        .rsplit('}')
        .next()
        .unwrap_or(expected)
        .rsplit(':')
        .next()
        .unwrap_or(expected);
    if !local.is_empty() && name.local != local {
        name.local = local.to_string();
    }
}

fn xml_row_spec(
    rows: &[moxml::document::ElementRow],
    ordinal: usize,
) -> moxml::document::ElementSpec {
    use moxml::document::{ContentRow, ContentSpec, ElementSpec};
    let row = &rows[ordinal];
    let mut spec = ElementSpec::new(row.name.clone());
    spec.namespaces = row.namespaces.clone();
    spec.attributes = row.attributes.clone();
    let mut content = Vec::with_capacity(row.content.len());
    for item in &row.content {
        content.push(match item {
            ContentRow::Text(text) => ContentSpec::Text(text.clone()),
            ContentRow::CData(text) => ContentSpec::CData(text.clone()),
            ContentRow::Comment(text) => ContentSpec::Comment(text.clone()),
            ContentRow::ProcessingInstruction { target, data } => {
                ContentSpec::ProcessingInstruction {
                    target: target.clone(),
                    data: data.clone(),
                }
            }
            ContentRow::EntityReference(name) => ContentSpec::Text(format!("&{name};")),
            ContentRow::Element(child) => ContentSpec::Element(xml_row_spec(rows, *child)),
        });
    }
    spec.content = content;
    spec
}

/// Select element ordinals by the supported XPath subset: absolute child
/// paths with `*` wildcards (`/Products/Product`, `/*/*`). A selector that
/// ends at the root returns the root element.
fn select_xml_elements(rows: &[moxml::document::ElementRow], selector: &str) -> Vec<usize> {
    if rows.is_empty() {
        return Vec::new();
    }
    let segments: Vec<&str> = selector
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        return vec![0];
    }
    let mut current = vec![0usize];
    for (depth, segment) in segments.iter().enumerate() {
        let mut matched = Vec::new();
        for ordinal in current {
            let row = &rows[ordinal];
            let name_matches = *segment == "*" || *segment == row.name.local;
            if !name_matches {
                continue;
            }
            if depth + 1 == segments.len() {
                matched.push(ordinal);
            } else {
                for item in &row.content {
                    if let moxml::document::ContentRow::Element(child) = item {
                        matched.push(*child);
                    }
                }
            }
        }
        current = matched;
        if current.is_empty() {
            break;
        }
    }
    current
}

// ---------------------------------------------------------------------------
// Collection validation (Ruby ConditionEvaluator)
// ---------------------------------------------------------------------------

/// Evaluate every validation condition of one `collection` block against the
/// imported instances. Returns `Validation failed: ...` strings.
pub fn evaluate_collection(collection: &LmlCollection, instances: &[ModelInstance]) -> Vec<String> {
    let mut errors = Vec::new();
    for condition in &collection.validations {
        if let Err(message) = evaluate_condition(condition, instances) {
            errors.push(format!("Validation failed: {message}"));
        }
    }
    errors
}

fn evaluate_condition(condition: &str, instances: &[ModelInstance]) -> Result<(), String> {
    if looks_like_block_condition(condition) {
        return evaluate_block(condition, instances);
    }
    if has_count_operator(condition) {
        return evaluate_count(condition, instances);
    }
    Err(format!("Unsupported condition: {condition}"))
}

fn looks_like_block_condition(condition: &str) -> bool {
    let trimmed = condition.trim_start();
    let rest = trimmed
        .strip_prefix("all?")
        .or_else(|| trimmed.strip_prefix("any?"))
        .map(str::trim_start);
    rest.is_some_and(|rest| rest.starts_with('{'))
}

fn has_count_operator(condition: &str) -> bool {
    // Ruby `condition.match?(/\bcount\s*[<>=]+/)`.
    let chars: Vec<char> = condition.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let at_boundary = i == 0 || !is_word_char(chars[i - 1]);
        if at_boundary && chars[i..].starts_with(&['c', 'o', 'u', 'n', 't']) {
            let mut j = i + 5;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && matches!(chars[j], '<' | '>' | '=') {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn evaluate_count(condition: &str, instances: &[ModelInstance]) -> Result<(), String> {
    let chars: Vec<char> = condition.chars().collect();
    let mut i = 0;
    let mut parsed = None;
    while i < chars.len() {
        let at_boundary = i == 0 || !is_word_char(chars[i - 1]);
        if at_boundary && chars[i..].starts_with(&['c', 'o', 'u', 'n', 't']) {
            let mut j = i + 5;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let op_start = j;
            while j < chars.len() && matches!(chars[j], '<' | '>' | '=') {
                j += 1;
            }
            let op: String = chars[op_start..j].iter().collect();
            if matches!(op.as_str(), ">=" | "<=" | "==" | ">" | "<") {
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                let digits_start = j;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                if j > digits_start {
                    let expected: i64 = chars[digits_start..j]
                        .iter()
                        .collect::<String>()
                        .parse()
                        .unwrap_or(0);
                    parsed = Some((op, expected));
                    break;
                }
            }
        }
        i += 1;
    }
    let Some((op, expected)) = parsed else {
        return Err(format!("Invalid count condition: {condition}"));
    };
    let actual = instances.len() as f64;
    let expected_f = expected as f64;
    let satisfied = match op.as_str() {
        ">=" => actual >= expected_f,
        "<=" => actual <= expected_f,
        "==" => (instances.len() as i64) == expected,
        ">" => actual > expected_f,
        "<" => actual < expected_f,
        _ => false,
    };
    if satisfied {
        Ok(())
    } else {
        Err(format!("{condition} (got {actual})"))
    }
}

#[derive(Clone, Debug, PartialEq)]
enum BlockLiteral {
    Integer(i64),
    Float(f64),
    String(String),
    Bool(bool),
    Nil,
}

fn evaluate_block(condition: &str, instances: &[ModelInstance]) -> Result<(), String> {
    let (quantifier, predicate) =
        parse_block(condition).ok_or_else(|| format!("Invalid block condition: {condition}"))?;
    let operator = [
        " >=", " <=", " ==", " !=", " >", " <", ">=", "<=", "==", "!=", ">", "<",
    ]
    .iter()
    .find_map(|candidate| {
        let trimmed = candidate.trim_start();
        predicate
            .find(trimmed)
            .map(|position| (trimmed.to_string(), position))
    });
    let Some((operator, position)) = operator else {
        return Err(format!("Unsupported predicate: {predicate}"));
    };
    let lhs = predicate[..position].trim();
    let rhs = predicate[position + operator.len()..].trim();
    let chain = parse_block_getter(lhs)?;
    let expected = parse_block_literal(rhs)?;
    let mut all = true;
    let mut any = false;
    for instance in instances {
        let matched = match read_instance_chain(instance, &chain) {
            Some(actual) => block_compare(&actual, &operator, &expected),
            None => false,
        };
        if matched {
            any = true;
        } else {
            all = false;
        }
    }
    let satisfied = if quantifier == "all" { all } else { any };
    if satisfied {
        Ok(())
    } else {
        let detail = if quantifier == "all" {
            "at least one"
        } else {
            "all"
        };
        Err(format!("{condition} (failed for {detail} instance)"))
    }
}

fn parse_block(condition: &str) -> Option<(String, String)> {
    let stripped = condition.trim();
    let quantifier = if stripped.starts_with("all?") {
        "all"
    } else if stripped.starts_with("any?") {
        "any"
    } else {
        return None;
    };
    let open = stripped.find('{')?;
    let close = stripped.rfind('}')?;
    if close <= open {
        return None;
    }
    let body = stripped[open + 1..close].trim();
    let rest = body.strip_prefix('|')?;
    let end = rest.find('|')?;
    let var = &rest[..end];
    if var.is_empty() || !var.chars().all(is_word_char) {
        return None;
    }
    let predicate = rest[end + 1..].trim();
    Some((quantifier.to_string(), predicate.to_string()))
}

fn parse_block_getter(lhs: &str) -> Result<Vec<String>, String> {
    let parts: Vec<String> = lhs.trim().split('.').map(str::to_string).collect();
    if parts.is_empty() {
        return Err(format!("Invalid attribute path: {lhs}"));
    }
    if parts.first().map(String::as_str) != Some("i") {
        return Err(format!("Block predicate must reference i: {lhs}"));
    }
    Ok(parts.into_iter().skip(1).collect())
}

/// Parse a block-predicate literal using the Ruby `ConditionEvaluator`
/// grammar: signed integer/float, single- or double-quoted string, booleans,
/// and `nil`/`null`.
fn parse_block_literal(token: &str) -> Result<BlockLiteral, String> {
    let stripped = token.trim();
    if is_signed_integer(stripped) {
        return stripped
            .parse::<i64>()
            .map(BlockLiteral::Integer)
            .map_err(|_| format!("Unsupported literal: {token}"));
    }
    if is_signed_float(stripped) {
        return stripped
            .parse::<f64>()
            .map(BlockLiteral::Float)
            .map_err(|_| format!("Unsupported literal: {token}"));
    }
    if stripped.len() >= 2
        && ((stripped.starts_with('"') && stripped.ends_with('"'))
            || (stripped.starts_with('\'') && stripped.ends_with('\'')))
    {
        return Ok(BlockLiteral::String(
            stripped[1..stripped.len() - 1].to_string(),
        ));
    }
    match stripped {
        "true" => Ok(BlockLiteral::Bool(true)),
        "false" => Ok(BlockLiteral::Bool(false)),
        "nil" | "null" => Ok(BlockLiteral::Nil),
        _ => Err(format!("Unsupported literal: {token}")),
    }
}

fn is_signed_integer(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    !body.is_empty() && body.chars().all(|c| c.is_ascii_digit())
}

fn is_signed_float(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    let Some((integer, fraction)) = body.split_once('.') else {
        return false;
    };
    !integer.is_empty()
        && !fraction.is_empty()
        && integer.chars().all(|c| c.is_ascii_digit())
        && fraction.chars().all(|c| c.is_ascii_digit())
}

/// Read `i.<attr>...` from a dynamic model instance. `count`/`size`/`length`
/// on a collection yields its length; missing fields and unsupported method
/// calls yield `None` (Ruby `NoMethodError` rescued as `false`).
fn read_instance_chain(instance: &ModelInstance, chain: &[String]) -> Option<BlockLiteral> {
    let mut current_value: Option<ModelValue> = None;
    for (index, step) in chain.iter().enumerate() {
        match (&current_value, index) {
            (None, 0) => {
                let field = instance.get(step)?;
                current_value = Some(field.clone());
            }
            (Some(ModelValue::Instance(nested)), _) => {
                let field = nested.get(step)?;
                current_value = Some(field.clone());
            }
            (Some(ModelValue::List(items)), _)
                if matches!(step.as_str(), "count" | "size" | "length") =>
            {
                return Some(BlockLiteral::Integer(items.len() as i64));
            }
            (Some(ModelValue::Map(map)), _) => {
                let field = map.get(step)?;
                current_value = Some(field.clone());
            }
            _ => return None,
        }
    }
    let value = current_value?;
    Some(model_value_to_block_literal(&value))
}

fn model_value_to_block_literal(value: &ModelValue) -> BlockLiteral {
    match value {
        ModelValue::Null => BlockLiteral::Nil,
        ModelValue::Bool(flag) => BlockLiteral::Bool(*flag),
        ModelValue::Text {
            builtin: crate::contracts::BuiltinType::Boolean,
            value,
        } => match value.to_ascii_lowercase().as_str() {
            "true" | "1" => BlockLiteral::Bool(true),
            "false" | "0" => BlockLiteral::Bool(false),
            _ => BlockLiteral::String(value.clone()),
        },
        ModelValue::Text { value, .. } | ModelValue::Number(value) => {
            if is_signed_integer(value) {
                value
                    .parse::<i64>()
                    .map(BlockLiteral::Integer)
                    .unwrap_or_else(|_| BlockLiteral::String(value.clone()))
            } else if is_signed_float(value) {
                value
                    .parse::<f64>()
                    .map(BlockLiteral::Float)
                    .unwrap_or_else(|_| BlockLiteral::String(value.clone()))
            } else {
                BlockLiteral::String(value.clone())
            }
        }
        ModelValue::List(_) => BlockLiteral::String(value.to_neutral().to_json_string()),
        ModelValue::Map(_) => BlockLiteral::String(value.to_neutral().to_json_string()),
        ModelValue::Instance(_) => BlockLiteral::String(String::new()),
    }
}

fn block_compare(actual: &BlockLiteral, operator: &str, expected: &BlockLiteral) -> bool {
    match operator {
        ">=" => numeric(actual) >= numeric(expected),
        "<=" => numeric(actual) <= numeric(expected),
        ">" => numeric(actual) > numeric(expected),
        "<" => numeric(actual) < numeric(expected),
        "==" => literals_equal(actual, expected),
        "!=" => !literals_equal(actual, expected),
        _ => false,
    }
}

fn numeric(value: &BlockLiteral) -> f64 {
    match value {
        BlockLiteral::Integer(value) => *value as f64,
        BlockLiteral::Float(value) => *value,
        BlockLiteral::String(text) => text.parse::<f64>().unwrap_or(0.0),
        BlockLiteral::Bool(_) | BlockLiteral::Nil => 0.0,
    }
}

fn literals_equal(left: &BlockLiteral, right: &BlockLiteral) -> bool {
    match (left, right) {
        (BlockLiteral::Integer(a), BlockLiteral::Integer(b)) => a == b,
        (BlockLiteral::Float(a), BlockLiteral::Float(b)) => a == b,
        (BlockLiteral::Integer(a), BlockLiteral::Float(b)) => (*a as f64) == *b,
        (BlockLiteral::Float(a), BlockLiteral::Integer(b)) => *a == (*b as f64),
        (BlockLiteral::String(a), BlockLiteral::String(b)) => a == b,
        (BlockLiteral::Bool(a), BlockLiteral::Bool(b)) => a == b,
        (BlockLiteral::Nil, BlockLiteral::Nil) => true,
        _ => false,
    }
}
