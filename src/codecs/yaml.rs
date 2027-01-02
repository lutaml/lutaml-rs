//! Generated YAML and YAML stream entry points over yeptris.
use super::{fail, hook_methods, q, rules, RustJsonEmitter};
use crate::contracts::*;
use std::{collections::BTreeMap, fmt::Write};

/// Emits YAML and YAMLS functions for the same static types as the JSON codec.
/// The consuming crate needs `yeptris = "=0.6.132"` and the `lutaml-rs/yaml` feature.
pub fn generate(bundle: &Bundle, bindings: &TypeBindings) -> ContractResult<SourceMap> {
    let mut projected = bundle.clone();
    for (id, model) in &mut projected.models {
        // The shared emitter compiles key/value mappings without changing the
        // models or the JSON artifact. A missing YAML mapping uses field names.
        model.mappings.json = model.mappings.yaml.clone();
        model.mappings.jsonl = None;
        model.mappings.yamls = None;
        model.mappings.hash = None;
        if !hook_methods(&rules(model)).is_empty() {
            return Err(yaml_error(fail(
                id,
                "",
                "generated YAML does not yet support custom hooks",
            )));
        }
    }
    let mut sources =
        RustJsonEmitter::generate_key_codecs(&projected, bindings, super::KeyFlavor::Yaml)
            .map_err(yaml_error)?;
    // A model declaring a separate `mappings.yamls` mapping gets a nested
    // override artifact compiled from that mapping; its `*_yamls` entry
    // points delegate there while `*_yaml` keeps the base YAML mapping.
    let yamls_ids: Vec<String> = bundle
        .models
        .iter()
        .filter(|(_, model)| model.mappings.yamls.is_some())
        .map(|(id, _)| id.clone())
        .collect();
    if yamls_ids.is_empty() {
        return Ok(sources);
    }
    let mut override_bundle = bundle.clone();
    for (id, model) in &mut override_bundle.models {
        if yamls_ids.contains(id) {
            if let Some(mapping) = model.mappings.yamls.as_deref().cloned() {
                model.mappings.yaml = Some(mapping);
            }
        }
        model.mappings.jsonl = None;
        model.mappings.yamls = None;
        model.mappings.hash = None;
        model.mappings.json = model.mappings.yaml.clone();
    }
    let override_sources =
        RustJsonEmitter::generate_key_codecs(&override_bundle, bindings, super::KeyFlavor::Yaml)
            .map_err(yaml_error)?;
    let override_source = override_sources
        .get("yaml_codecs.rs")
        .expect("yaml codec source");
    let nested = override_source.replace(
        "use super::{contracts, models, values};",
        "use super::super::{contracts, models, values};",
    );
    let main = sources
        .get_mut("yaml_codecs.rs")
        .expect("yaml codec source");
    let names = crate::generator::model_names(bundle)?;
    for id in &yamls_ids {
        let name = names
            .get(id)
            .ok_or_else(|| yaml_error(fail(id, "", "unknown model name")))?;
        let original =
            format!("pub use mapping::{{read_{name}_yaml, write_{name}_yaml, write_{name}_yaml_with_options, read_{name}_yamls, write_{name}_yamls}};");
        let replacement = format!(
            "pub use mapping::{{read_{name}_yaml, write_{name}_yaml, write_{name}_yaml_with_options}};\npub use yamls_override::{{read_{name}_yamls, write_{name}_yamls}};"
        );
        if !main.contains(&original) {
            return Err(yaml_error(fail(
                id,
                "",
                "missing generated YAML re-export for separate yamls mapping",
            )));
        }
        *main = main.replace(&original, &replacement);
    }
    main.push_str(&format!(
        "\n#[allow(dead_code)]\nmod yamls_override {{\n{nested}\n}}\n"
    ));
    Ok(sources)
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
pub(super) fn coerce_member(out: &mut String, a: &Attribute, id: &str) {
    let TypeRef::Builtin { name } = &a.value_type else {
        return;
    };
    if matches!(name, BuiltinType::Hash) {
        return;
    }
    if *name == BuiltinType::Float {
        // Psych resolves `.nan`/`.inf`/`-.inf` to non-finite Float values; the
        // portable YAML tree carries them as the same strings as quoted
        // "NaN"/"Infinity" text, so the portable float field refuses both with
        // the named non-finite clause instead of coercing `.nan` to 0.0.
        let qi = super::q(id);
        let qn = super::q(&a.name);
        let check = format!(
            "if let Value::String(s)=&value {{ if matches!(s.as_str(),\"NaN\"|\"Infinity\"|\"-Infinity\") {{ return Err(failure(ErrorReason::InvalidDocument,{qi},{qn},\"/input\",\"refused clause type.float.non-finite: YAML non-finite float scalar has no portable wire form\")); }} }}"
        );
        if matches!(a.collection, Collection::Bounded { .. }) {
            writeln!(
                out,
                "if let Value::Array(values) = &mut v {{ for value in values {{ {check} }} }}"
            )
            .unwrap();
        } else {
            writeln!(out, "{{ let value = &mut v; {check} }}").unwrap();
        }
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
fn write_{name}_yaml_wire(model: &{name}) -> ContractResult<serde_json::Value> {{
    {sort_write}model.validate_shape().map_err(|e| yaml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/output", e.reason)))?;
    let data = serde_json::to_value(model).map_err(|e| yaml_failure({id}, "/output", e))?;
    let {wire_mut}wire = encode_{name}(data, true).map_err(yaml_error)?;
{projection}    Ok(wire)
}}
#[allow(non_snake_case)]
pub fn write_{name}_yaml(model: &{name}) -> ContractResult<String> {{
    let wire = write_{name}_yaml_wire(model)?;
    yaml_psych_dump(&wire).map_err(|e| yaml_failure({id}, "/output", e))
}}
#[allow(non_snake_case)]
pub fn write_{name}_yaml_with_options(model: &{name}, options: &lutaml_rs::yaml_options::YamlSerializeOptions) -> ContractResult<String> {{
    let wire = write_{name}_yaml_wire(model)?;
    let plan = options.plan(&wire).map_err(|error| error.to_contract_error(Some({id})))?;
    yaml_psych_dump_with_options(&wire, plan.indent, plan.line_width, plan.canonical, plan.header, plan.default_layout)
        .map_err(|e| yaml_failure({id}, "/output", e))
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
            "pub use mapping::{{read_{name}_yaml, write_{name}_yaml, write_{name}_yaml_with_options, read_{name}_yamls, write_{name}_yamls}};"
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
