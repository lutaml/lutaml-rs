//! Generated YAML and YAML stream entry points over yeptris.
use super::{fail, hook_methods, provenance_guard, q, rules, RustJsonEmitter};
use crate::contracts::*;
use std::{collections::BTreeMap, fmt::Write};

/// Emits YAML and YAMLS functions for the same static types as the JSON codec.
/// The consuming crate needs `yeptris = "=0.6.106"` and the `lutaml-rs/yaml` feature.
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
        .generate_key_codecs(&projected, bindings, true)
        .map_err(yaml_error)
}

fn yaml_error(mut error: Box<ContractError>) -> Box<ContractError> {
    error.format = Some("yaml".into());
    if let Some(path) = error.location.strip_suffix("/mappings/json") {
        error.location = format!("{path}/mappings/yaml");
    }
    error
}

pub(super) fn numeric_member(out: &mut String, a: &Attribute, id: &str, encode: bool) {
    let TypeRef::Builtin { name } = &a.value_type else {
        return;
    };
    let incoming = name.is_integer()
        || matches!(
            name,
            BuiltinType::Decimal | BuiltinType::Rational | BuiltinType::Float
        );
    let outgoing = name.is_integer() || matches!(name, BuiltinType::Float);
    if (encode && !outgoing) || (!encode && !incoming) {
        return;
    }
    let scalar = if encode {
        format!("yaml_number(value, {}, {})?;", q(id), q(&a.name))
    } else {
        let exact = !matches!(name, BuiltinType::Float);
        format!(
            "if let Value::Number(n) = value {{ if {exact} && n.is_f64() {{ return Err(yaml_error(failure(ErrorReason::InvalidDocument, {}, {}, \"/input\", \"exact YAML numbers outside the native integer range must be quoted\"))); }} *value = Value::String(n.to_string()); }}",
            q(id),
            q(&a.name),
        )
    };
    if matches!(a.collection, Collection::Bounded { .. }) {
        writeln!(
            out,
            "if let Value::Array(values) = &mut v {{ for value in values {{ {scalar} }} }}"
        )
        .unwrap();
    } else {
        writeln!(out, "{{ let value = &mut v; {scalar} }}").unwrap();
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
    let guard = provenance_guard(bundle);
    for (id, name) in names {
        let id = q(id);
        writeln!(out, r#"
#[allow(non_snake_case)]
fn decode_yaml_{name}(wire: yeptris::Value) -> ContractResult<{name}> {{
    let data = decode_{name}(from_yaml(wire, {id})?, false).map_err(yaml_error)?;
    let mut model: {name} = serde_json::from_value(data).map_err(|e| yaml_failure({id}, "/input", e))?;
    model.apply_defaults().map_err(|e| yaml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/input", e.reason)))?;
    model.validate_shape().map_err(|e| yaml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/input", e.reason)))?;
    Ok(model)
}}
#[allow(non_snake_case)]
pub fn read_{name}_yaml(input: &str) -> ContractResult<{name}> {{
    let doc = yeptris::Document::parse(input.as_bytes()).map_err(|e| yaml_failure({id}, "/input", e))?;
    if doc.document_count() != 1 {{
        return Err(yaml_failure({id}, "/input", "expected one YAML document"));
    }}
    let value = yeptris::Value::from_document(&doc).map_err(|e| yaml_failure({id}, "/input", e))?;
    decode_yaml_{name}(value)
}}
#[allow(non_snake_case)]
pub fn write_{name}_yaml(model: &{name}) -> ContractResult<String> {{
    model.validate_shape().map_err(|e| yaml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/output", e.reason)))?;
    {guard}
    let data = serde_json::to_value(model).map_err(|e| yaml_failure({id}, "/output", e))?;
    let wire = encode_{name}(data, true).map_err(yaml_error)?;
    let value = to_yaml(wire, {id})?;
    let options = yeptris::EmitOptions::new().explicit_document_start(true);
    let text = yeptris::to_string_with(&value, &options).map_err(|e| yaml_failure({id}, "/output", e))?;
    Ok(format!("{{text}}\n"))
}}
#[allow(non_snake_case)]
pub fn read_{name}_yamls(input: &str, mut warn: impl FnMut(&ContractError)) -> ContractResult<Vec<{name}>> {{
    let mut models = Vec::new();
    let mut first_error = None;
    for document in yeptris::each_document(input.as_bytes()) {{
        match document {{
            Ok(yeptris::Value::Null) => (),
            Ok(value) => models.push(decode_yaml_{name}(value)?),
            Err(e) => {{
                let error = yaml_failure({id}, "/input", e);
                warn(&error);
                first_error.get_or_insert(error);
            }}
        }}
    }}
    if models.is_empty() {{
        if let Some(error) = first_error {{ return Err(error); }}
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
"#).unwrap();
    }
    out.push_str("}\n");
    for name in names.values() {
        writeln!(out, "pub use mapping::{{read_{name}_yaml, write_{name}_yaml, read_{name}_yamls, write_{name}_yamls}};").unwrap();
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
fn yaml_number(value: &mut Value, id: &str, member: &str) -> ContractResult<()> {
    if let Value::String(text) = value {
        *value = Value::Number(text.parse().map_err(|e|
            yaml_error(failure(ErrorReason::InvalidDocument, id, member, "/output", e)))?);
    }
    Ok(())
}
fn from_yaml(value: yeptris::Value, id: &str) -> ContractResult<Value> {
    use yeptris::{Number, Value as Yaml};
    Ok(match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(b) => Value::Bool(b),
        Yaml::Number(Number::I64(n)) => n.into(),
        Yaml::Number(Number::U64(n)) => n.into(),
        Yaml::Number(Number::F64(n)) => Value::Number(serde_json::Number::from_f64(n)
            .ok_or_else(|| yaml_failure(id, "/input", "non-finite YAML number"))?),
        Yaml::String(s) => Value::String(s),
        Yaml::Sequence(items) => Value::Array(items.into_iter().map(|item| from_yaml(item, id))
            .collect::<ContractResult<_>>()?),
        Yaml::Mapping(entries) => {
            let mut map = Map::new();
            for (key, value) in entries.0 {
                let Yaml::String(key) = key else {
                    return Err(yaml_failure(id, "/input", "expected a string YAML key"));
                };
                if key == "<<" || map.contains_key(&key) {
                    return Err(yaml_failure(id, "/input", "YAML merge or duplicate key"));
                }
                map.insert(key, from_yaml(value, id)?);
            }
            Value::Object(map)
        }
        Yaml::Tagged(_) => return Err(yaml_failure(id, "/input", "explicit YAML tags are unsupported")),
    })
}
fn to_yaml(value: Value, id: &str) -> ContractResult<yeptris::Value> {
    use yeptris::{Mapping, Number, Value as Yaml};
    Ok(match value {
        Value::Null => Yaml::Null,
        Value::Bool(b) => Yaml::Bool(b),
        Value::String(s) => Yaml::String(s),
        Value::Number(n) => {
            let text = n.to_string();
            let number = if let Some(value) = n.as_i64() {
                Number::I64(value)
            } else if let Some(value) = n.as_u64() {
                Number::U64(value)
            } else if let Some(value) = n.as_f64().filter(|v| {
                serde_json::Number::from_f64(*v).is_some_and(|roundtrip| roundtrip.to_string() == text)
            }) {
                Number::F64(value)
            } else {
                return Err(yaml_failure(id, "/output", "number exceeds yeptris precision"));
            };
            Yaml::Number(number)
        }
        Value::Array(items) => Yaml::Sequence(items.into_iter().map(|item| to_yaml(item, id))
            .collect::<ContractResult<_>>()?),
        Value::Object(map) => Yaml::Mapping(Mapping(map.into_iter().map(|(key, value)|
            Ok((Yaml::String(key), to_yaml(value, id)?))).collect::<ContractResult<_>>()?)),
    })
}
"#;
