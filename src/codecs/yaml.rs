//! Generated YAML and YAML stream entry points over yeptris.
use super::{fail, hook_methods, q, rules, RustJsonEmitter};
use crate::contracts::*;
use std::{collections::BTreeMap, fmt::Write};

/// Emits YAML and YAMLS functions for the same static types as the JSON codec.
/// The consuming crate needs `yeptris = "=0.6.113"` and the `lutaml-rs/yaml` feature.
pub fn generate(bundle: &Bundle, bindings: &TypeBindings) -> ContractResult<SourceMap> {
    let mut projected = bundle.clone();
    for (id, model) in &mut projected.models {
        // The shared emitter compiles key/value mappings without changing the
        // models or the JSON artifact. A missing YAML mapping uses field names.
        model.mappings.json = model.mappings.yaml.clone();
        if !hook_methods(&rules(model)).is_empty() {
            return Err(yaml_error(fail(
                id,
                "",
                "generated YAML does not yet support custom hooks",
            )));
        }
    }
    RustJsonEmitter
        .generate_key_codecs(&projected, bindings, false, true)
        .map_err(yaml_error)
}

fn yaml_error(mut error: Box<ContractError>) -> Box<ContractError> {
    error.format = Some("yaml".into());
    if let Some(path) = error.location.strip_suffix("/mappings/json") {
        error.location = format!("{path}/mappings/yaml");
    }
    error
}

/// Exact decimal/rational YAML numbers arrive as neutral JSON numbers from
/// yeptris; convert them to their lexical string before the exact boundary.
pub(super) fn numeric_member(out: &mut String, a: &Attribute, id: &str, encode: bool) {
    if encode {
        return;
    }
    let TypeRef::Builtin {
        name: BuiltinType::Decimal | BuiltinType::Rational,
    } = &a.value_type
    else {
        return;
    };
    let convert = "if let Value::Number(n) = value { *value = Value::String(n.to_string()); }";
    if matches!(a.collection, Collection::Bounded { .. }) {
        writeln!(
            out,
            "if let Value::Array(values) = &mut v {{ for value in values {{ {convert} }} }}"
        )
        .unwrap();
    } else {
        writeln!(out, "{{ let value = &mut v; {convert} }}").unwrap();
    }
    let _ = id;
}

/// Ruby YAML 1.1 plain scalars resolve to booleans or numbers before the
/// attribute cast; Psych leaves single-letter `y`/`n` as strings, which the
/// boolean cast accepts, and string attributes cast a scalar with `to_s`.
pub(super) fn coerce_member(out: &mut String, a: &Attribute, _id: &str) {
    let TypeRef::Builtin { name } = &a.value_type else {
        return;
    };
    if matches!(name, BuiltinType::Hash) {
        return;
    }
    let transform = if *name == BuiltinType::Boolean {
        "if let Value::String(s)=&value {\
            let lowered=s.to_ascii_lowercase();\
            if matches!(lowered.as_str(),\"true\"|\"t\"|\"yes\"|\"y\"|\"1\"){*value=Value::Bool(true);}\
            else if matches!(lowered.as_str(),\"false\"|\"f\"|\"no\"|\"n\"|\"0\"){*value=Value::Bool(false);}\
         } else if let Value::Number(n)=&value {\
            if n.as_str()==\"1\"{*value=Value::Bool(true);} else if n.as_str()==\"0\"{*value=Value::Bool(false);}\
         }"
    } else if matches!(
        name,
        BuiltinType::Integer
            | BuiltinType::PositiveInteger
            | BuiltinType::NonNegativeInteger
            | BuiltinType::Decimal
            | BuiltinType::Rational
            | BuiltinType::Float
    ) {
        return;
    } else {
        "match &value {\
            Value::Bool(flag)=>{*value=Value::String(flag.to_string());}\
            Value::Number(n)=>{*value=Value::String(n.to_string());}\
            _=>{}\
         }"
    };
    if matches!(a.collection, Collection::Bounded { .. }) {
        writeln!(
            out,
            "if let Value::Array(values) = &mut v {{ for value in values {{ {transform} }} }}"
        )
        .unwrap();
    } else {
        writeln!(out, "{{ let value = &mut v; {transform} }}").unwrap();
    }
}

pub(super) fn finish(
    bundle: &Bundle,
    names: &BTreeMap<String, String>,
    shared: String,
) -> ContractResult<SourceMap> {
    // Keep shared helpers private to the YAML artifact, including the JSON
    // boundary functions that the shared emitter produces.
    let mut out = format!(
        "// Generated model-specific YAML codecs.\n#[allow(unused_imports)]\nuse super::{{contracts, models, values}};\n#[allow(dead_code)]\nmod mapping {{\n{shared}\n"
    );
    out.push_str(RUNTIME);
    out.push_str(include_str!("yaml_runtime.rs.txt"));
    let sort = crate::generator::has_collection_sort(bundle);
    let sort_read = if sort {
        "model.__lml_sort_collections();"
    } else {
        ""
    };
    let sort_write = if sort {
        "let mut sorted = model.clone(); sorted.__lml_sort_collections(); let model = &sorted;"
    } else {
        ""
    };
    for (id, name) in names {
        let mut projection = String::new();
        for attribute in &bundle.models[id].attributes {
            let helper = match &attribute.value_type {
                TypeRef::Builtin { name }
                    if matches!(
                        name,
                        BuiltinType::DateWithTimezone
                            | BuiltinType::DateTime
                            | BuiltinType::DateTimeWithTimezone
                            | BuiltinType::Time
                    ) =>
                {
                    "ruby_second_resolution_datetime_text"
                }
                _ => continue,
            };
            let key = q(&attribute.name);
            let call = format!("lutaml_rs::values::lexical::{helper}(text)");
            match attribute.collection {
                Collection::Scalar(_) => writeln!(
                    projection,
                    "    if let Some(Value::String(text)) = wire.get_mut({key}) {{ if let Some(projected) = {call} {{ *text = projected; }} }}"
                )
                .unwrap(),
                Collection::Bounded { .. } => writeln!(
                    projection,
                    "    if let Some(Value::Array(items)) = wire.get_mut({key}) {{ for item in items {{ if let Value::String(text) = item {{ if let Some(projected) = {call} {{ *text = projected; }} }} }} }}"
                )
                .unwrap(),
            }
        }
        let wire_mut = if projection.is_empty() { "" } else { "mut " };
        let id = q(id);
        writeln!(
            out,
            r#"
#[allow(non_snake_case)]
fn decode_yaml_{name}(wire: serde_json::Value) -> ContractResult<{name}> {{
    let data = decode_{name}(wire, true).map_err(yaml_error)?;
    let mut model: {name} = serde_json::from_value(data).map_err(|e| yaml_failure({id}, "/input", e))?;
    model.apply_defaults().map_err(|e| yaml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/input", e.reason)))?;
    {sort_read}model.validate_shape().map_err(|e| yaml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/input", e.reason)))?;
    Ok(model)
}}
#[allow(non_snake_case)]
pub fn read_{name}_yaml(input: &str) -> ContractResult<{name}> {{
    let value = yaml11_parse_document(input.as_bytes()).map_err(|e| yaml_failure({id}, "/input", e))?;
    decode_yaml_{name}(value)
}}
#[allow(non_snake_case)]
pub fn write_{name}_yaml(model: &{name}) -> ContractResult<String> {{
    {sort_write}model.validate_shape().map_err(|e| yaml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/output", e.reason)))?;
    let data = serde_json::to_value(model).map_err(|e| yaml_failure({id}, "/output", e))?;
    let {wire_mut}wire = encode_{name}(data, true).map_err(yaml_error)?;
{projection}    yaml_psych_dump(&wire).map_err(|e| yaml_failure({id}, "/output", e))
}}
#[allow(non_snake_case)]
pub fn read_{name}_yamls(input: &str, mut warn: impl FnMut(&ContractError)) -> ContractResult<Vec<{name}>> {{
    let (documents, warnings) = yaml11_parse_stream(input.as_bytes()).map_err(|e| yaml_failure({id}, "/input", e))?;
    for warning in warnings {{
        warn(&yaml_failure({id}, "/input", warning));
    }}
    let mut models = Vec::new();
    for value in documents {{
        if !value.is_null() {{
            models.push(decode_yaml_{name}(value)?);
        }}
    }}
    Ok(models)
}}
#[allow(non_snake_case)]
pub fn write_{name}_yamls(models: &[{name}]) -> ContractResult<String> {{
    let mut stream = String::new();
    for model in models {{
        stream.push_str(&write_{name}_yaml(model)?);
    }}
    stream.pop();
    Ok(stream)
}}
"#
        )
        .unwrap();
    }
    out.push_str("}\n");
    for name in names.values() {
        writeln!(
            out,
            "pub use mapping::{{read_{name}_yaml, write_{name}_yaml, read_{name}_yamls, write_{name}_yamls}};"
        )
        .unwrap();
    }
    Ok(BTreeMap::from([("yaml_codecs.rs".into(), out)]))
}

const RUNTIME: &str = r#"
fn yaml_error(mut error: Box<ContractError>) -> Box<ContractError> {
    error.format = Some("yaml".into());
    error
}
fn yaml_failure(id: &str, path: &str, detail: impl ToString) -> Box<ContractError> {
    yaml_error(failure(ErrorReason::InvalidDocument, id, "", path, detail))
}
"#;
