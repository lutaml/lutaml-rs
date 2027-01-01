//! Generated RDF/linked-data codecs over the portable `mappings.rdf` wire.
//!
//! A bundle whose models declare `mappings.rdf` generates `rdf_codecs.rs`
//! with `read`/`write` entry points for the three Ruby RDF formats:
//!
//! * `read_<Model>_jsonld` / `write_<Model>_jsonld`
//! * `read_<Model>_yamlld` / `write_<Model>_yamlld`
//! * `read_<Model>_turtle` / `write_<Model>_turtle`
//!
//! Attribute values travel through an identity key-value projection (the same
//! `decode_*`/`encode_*` helpers the generated LML codecs use) so the RDF
//! transform sees Ruby attribute names and Ruby-native scalar shapes. Member
//! models are attached by their declared model type; collections carry the
//! scalar-to-array coercion Ruby models apply.
//!
//! `_with_bindings` variants accept trusted host bindings for declarations
//! that name Ruby Proc equivalents (`subject: { host: ... }` and
//! `link: { host: ... }`); the default entry points install no bindings and
//! refuse with the named `format.rdf.host-binding` clause.
use super::RustJsonEmitter;
use crate::contracts::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Generates `rdf_codecs.rs` when at least one model declares `mappings.rdf`.
pub fn generate(bundle: &Bundle, bindings: &TypeBindings) -> ContractResult<SourceMap> {
    if !bundle.models.values().any(|m| m.mappings.rdf.is_some()) {
        return Ok(BTreeMap::new());
    }
    let edges = member_edges(bundle)?;
    reject_cycles(&edges)?;
    let mut projected = bundle.clone();
    for model in projected.models.values_mut() {
        model.mappings.json = Some(identity_mapping(model));
    }
    let mut sources = RustJsonEmitter.generate_json_codecs(&projected, bindings)?;
    let shared = sources
        .remove("json_codecs.rs")
        .expect("JSON key codec source");
    let names = crate::generator::model_names(&projected)?;
    finish(bundle, &names, &edges, shared).map_err(rdf_error)
}

fn rdf_error(mut error: Box<ContractError>) -> Box<ContractError> {
    if error
        .format
        .as_deref()
        .is_none_or(|format| format == "json")
    {
        error.format = Some("rdf".into());
    }
    error
}

fn q(value: &str) -> String {
    format!("{value:?}")
}

/// Identity attribute mapping used to reuse the generated JSON codec's
/// `decode_*`/`encode_*` helpers. Nil values are omitted (Ruby skips nil
/// attributes), empty values are kept (Ruby emits empty collections and skips
/// empty strings in the RDF transform itself), and defaults render.
fn identity_mapping(model: &ModelDocument) -> KeyMapping {
    let rules = model
        .attributes
        .iter()
        .map(|attribute| KeyRule {
            key: vec![attribute.name.clone()],
            to: attribute.name.clone(),
            render: Some(RenderPolicy {
                nil: RenderAction::Omit,
                empty: RenderAction::Boolean(true),
                default: RenderAction::Boolean(true),
            }),
            ..Default::default()
        })
        .collect();
    KeyMapping {
        rules,
        ..Default::default()
    }
}

/// Member attribute → child model edges for models with RDF declarations.
fn member_edges(bundle: &Bundle) -> ContractResult<BTreeMap<String, Vec<(String, String)>>> {
    let mut edges = BTreeMap::new();
    for (id, model) in &bundle.models {
        let Some(declaration) = &model.mappings.rdf else {
            continue;
        };
        let mut list = Vec::new();
        for member in &declaration.members {
            let Some(attribute) = model
                .attributes
                .iter()
                .find(|attribute| attribute.name == member.attr)
            else {
                continue;
            };
            // Polymorphic and reference attributes resolve their member class
            // at runtime in Ruby; a static generated child mapping cannot.
            if attribute.discriminator.is_some() || attribute.reference.is_some() {
                continue;
            }
            let TypeRef::Model { id: child } = &attribute.value_type else {
                continue;
            };
            // Ruby `member_mapping_for` returns nil for an unmapped member
            // class, so an RDF-less child attaches no mapping.
            if bundle
                .models
                .get(child)
                .is_some_and(|model| model.mappings.rdf.is_some())
            {
                list.push((member.attr.clone(), child.clone()));
            }
        }
        edges.insert(id.clone(), list);
    }
    Ok(edges)
}

fn reject_cycles(edges: &BTreeMap<String, Vec<(String, String)>>) -> ContractResult<()> {
    fn visit(
        id: &str,
        edges: &BTreeMap<String, Vec<(String, String)>>,
        state: &mut BTreeMap<String, bool>,
        stack: &mut Vec<String>,
    ) -> ContractResult<()> {
        if state.get(id) == Some(&true) {
            let mut path: Vec<&str> = stack.iter().map(String::as_str).collect();
            path.push(id);
            return Err(Box::new(ContractError {
                reason: ErrorReason::UnsupportedMapping,
                model_id: Some(id.to_owned()),
                attribute: None,
                format: Some("rdf".into()),
                rule: None,
                location: "/mappings/rdf/members".into(),
                klass: Some(id.to_owned()),
                detail: Some(format!(
                    "cyclic RDF member mapping has no finite generated model: {}",
                    path.join(" -> ")
                )),
            }));
        }
        if state.get(id) == Some(&false) {
            return Ok(());
        }
        state.insert(id.to_owned(), true);
        stack.push(id.to_owned());
        if let Some(children) = edges.get(id) {
            for (_, child) in children {
                visit(child, edges, state, stack)?;
            }
        }
        stack.pop();
        state.insert(id.to_owned(), false);
        Ok(())
    }
    let mut state = BTreeMap::new();
    let mut stack = Vec::new();
    for id in edges.keys() {
        visit(id, edges, &mut state, &mut stack)?;
    }
    Ok(())
}

fn finish(
    bundle: &Bundle,
    names: &BTreeMap<String, String>,
    edges: &BTreeMap<String, Vec<(String, String)>>,
    shared: String,
) -> ContractResult<SourceMap> {
    let mut out = format!(
        "// Generated model-specific RDF/linked-data codecs.\n#[allow(unused_imports)]\nuse super::{{contracts, models, values}};\n#[allow(dead_code)]\nmod mapping {{\n{shared}\n"
    );
    out.push_str(RUNTIME);
    let mut exported: BTreeSet<String> = BTreeSet::new();
    for (id, name) in names {
        let Some(declaration) = bundle
            .models
            .get(id)
            .and_then(|model| model.mappings.rdf.as_ref())
        else {
            continue;
        };
        let id_q = q(id);
        let declaration_json = serde_json::to_string(declaration).map_err(|error| {
            Box::new(ContractError {
                reason: ErrorReason::InvalidDocument,
                model_id: Some(id.clone()),
                attribute: None,
                format: Some("rdf".into()),
                rule: None,
                location: "/mappings/rdf".into(),
                klass: Some(id.clone()),
                detail: Some(error.to_string()),
            })
        })?;
        let declaration_q = q(&declaration_json);
        writeln!(
            out,
            r#"
#[allow(non_snake_case)]
fn rdf_model_{name}() -> lutaml_rs::rdf::RdfModel {{
    let declaration: lutaml_rs::contracts::RdfMappingDeclaration = serde_json::from_str({declaration_q}).expect("validated RDF mapping declaration");
    let mut model = lutaml_rs::rdf::RdfModel::from_declaration(&declaration).expect("validated RDF mapping declaration");
"#
        )
        .unwrap();
        let model = &bundle.models[id];
        let declared = model
            .attributes
            .iter()
            .map(|attribute| q(&attribute.name))
            .collect::<Vec<_>>()
            .join(", ");
        for attribute in &model.attributes {
            if matches!(attribute.collection, Collection::Bounded { .. }) {
                writeln!(out, "    model = model.collection({});", q(&attribute.name)).unwrap();
            }
        }
        for (attr, child) in edges.get(id).into_iter().flatten() {
            let child_name = &names[child];
            writeln!(
                out,
                "    model = model.with_member({}, rdf_model_{child_name}());",
                q(attr)
            )
            .unwrap();
        }
        out.push_str("    model\n}\n");
        writeln!(
            out,
            r#"
#[allow(non_snake_case)]
fn rdf_read_{name}(mut attrs: Value) -> ContractResult<{name}> {{
    rdf_retain_declared(&mut attrs, &[{declared}]);
    let data = decode_{name}(attrs, true).map_err(rdf_codec_error)?;
    let mut model: {name} = serde_json::from_value(data).map_err(|e| rdf_failure({id_q}, "/input", e))?;
    model.apply_defaults().map_err(|e| rdf_codec_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/input", e.reason)))?;
    model.validate_shape().map_err(|e| rdf_codec_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/input", e.reason)))?;
    Ok(model)
}}
#[allow(non_snake_case)]
fn rdf_write_{name}(model: &{name}) -> ContractResult<Value> {{
    model.validate_shape().map_err(|e| rdf_codec_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/output", e.reason)))?;
    let data = serde_json::to_value(model).map_err(|e| rdf_failure({id_q}, "/output", e))?;
    encode_{name}(data, true).map_err(rdf_codec_error)
}}

#[allow(non_snake_case)]
pub fn read_{name}_jsonld(input: &str) -> ContractResult<{name}> {{
    read_{name}_jsonld_with_bindings(input, &lutaml_rs::rdf::RdfHostBindings::default())
}}
#[allow(non_snake_case)]
pub fn read_{name}_jsonld_with_bindings(input: &str, bindings: &lutaml_rs::rdf::RdfHostBindings) -> ContractResult<{name}> {{
    let attrs = lutaml_rs::jsonld::from_jsonld_with_bindings(input, &rdf_model_{name}(), bindings)
        .map_err(|e| e.to_contract_error({id_q}, "/input"))?;
    rdf_read_{name}(attrs)
}}
#[allow(non_snake_case)]
pub fn write_{name}_jsonld(model: &{name}) -> ContractResult<String> {{
    write_{name}_jsonld_with_options(model, &lutaml_rs::json_options::JsonGeneratorOptions::default())
}}
#[allow(non_snake_case)]
pub fn write_{name}_jsonld_with_options(model: &{name}, options: &lutaml_rs::json_options::JsonGeneratorOptions) -> ContractResult<String> {{
    let attrs = rdf_write_{name}(model)?;
    lutaml_rs::jsonld::to_jsonld(&attrs, &rdf_model_{name}(), options)
        .map_err(|e| e.to_contract_error({id_q}, "/output"))
}}
#[allow(non_snake_case)]
pub fn write_{name}_jsonld_with_bindings(model: &{name}, bindings: &lutaml_rs::rdf::RdfHostBindings) -> ContractResult<String> {{
    let attrs = rdf_write_{name}(model)?;
    lutaml_rs::jsonld::to_jsonld_with_bindings(&attrs, &rdf_model_{name}(), bindings, &lutaml_rs::json_options::JsonGeneratorOptions::default())
        .map_err(|e| e.to_contract_error({id_q}, "/output"))
}}

#[allow(non_snake_case)]
pub fn read_{name}_yamlld(input: &str) -> ContractResult<{name}> {{
    read_{name}_yamlld_with_bindings(input, &lutaml_rs::rdf::RdfHostBindings::default())
}}
#[allow(non_snake_case)]
pub fn read_{name}_yamlld_with_bindings(input: &str, bindings: &lutaml_rs::rdf::RdfHostBindings) -> ContractResult<{name}> {{
    let attrs = lutaml_rs::yamlld::from_yamlld_with_bindings(input, &rdf_model_{name}(), bindings)
        .map_err(|e| e.to_contract_error({id_q}, "/input"))?;
    rdf_read_{name}(attrs)
}}
#[allow(non_snake_case)]
pub fn write_{name}_yamlld(model: &{name}) -> ContractResult<String> {{
    write_{name}_yamlld_with_bindings(model, &lutaml_rs::rdf::RdfHostBindings::default())
}}
#[allow(non_snake_case)]
pub fn write_{name}_yamlld_with_bindings(model: &{name}, bindings: &lutaml_rs::rdf::RdfHostBindings) -> ContractResult<String> {{
    let attrs = rdf_write_{name}(model)?;
    lutaml_rs::yamlld::to_yamlld_with_bindings(&attrs, &rdf_model_{name}(), bindings)
        .map_err(|e| e.to_contract_error({id_q}, "/output"))
}}
#[allow(non_snake_case)]
pub fn write_{name}_yamlld_with_options(model: &{name}, options: &lutaml_rs::yamlld::YamlLdOptions) -> ContractResult<String> {{
    let attrs = rdf_write_{name}(model)?;
    lutaml_rs::yamlld::to_yamlld_with_options(&attrs, &rdf_model_{name}(), options)
        .map_err(|e| e.to_contract_error({id_q}, "/output"))
}}

#[allow(non_snake_case)]
pub fn read_{name}_turtle(input: &str) -> ContractResult<{name}> {{
    read_{name}_turtle_with_bindings(input, &lutaml_rs::rdf::RdfHostBindings::default())
}}
#[allow(non_snake_case)]
pub fn read_{name}_turtle_with_bindings(input: &str, bindings: &lutaml_rs::rdf::RdfHostBindings) -> ContractResult<{name}> {{
    let graph = lutaml_rs::turtle::parse(input);
    let attrs = lutaml_rs::turtle::data_to_model_with_bindings(&graph, &rdf_model_{name}(), bindings)
        .map_err(|e| e.to_contract_error("turtle", {id_q}, "/input"))?;
    rdf_read_{name}(attrs)
}}
#[allow(non_snake_case)]
pub fn write_{name}_turtle(model: &{name}) -> ContractResult<String> {{
    write_{name}_turtle_with_bindings(model, &lutaml_rs::rdf::RdfHostBindings::default())
}}
#[allow(non_snake_case)]
pub fn write_{name}_turtle_with_bindings(model: &{name}, bindings: &lutaml_rs::rdf::RdfHostBindings) -> ContractResult<String> {{
    let attrs = rdf_write_{name}(model)?;
    lutaml_rs::turtle::model_to_turtle_with_bindings(&attrs, &rdf_model_{name}(), bindings)
        .map_err(|e| e.to_contract_error("turtle", {id_q}, "/output"))
}}
"#
        )
        .unwrap();
        exported.insert(name.clone());
    }
    out.push_str("}\n");
    for name in &exported {
        let mut functions = Vec::new();
        for suffix in [
            "_jsonld",
            "_jsonld_with_bindings",
            "_yamlld",
            "_yamlld_with_bindings",
            "_turtle",
            "_turtle_with_bindings",
        ] {
            functions.push(format!("read_{name}{suffix}"));
        }
        for suffix in [
            "_jsonld",
            "_jsonld_with_bindings",
            "_jsonld_with_options",
            "_yamlld",
            "_yamlld_with_bindings",
            "_yamlld_with_options",
            "_turtle",
            "_turtle_with_bindings",
        ] {
            functions.push(format!("write_{name}{suffix}"));
        }
        writeln!(out, "pub use mapping::{{{}}};", functions.join(", ")).unwrap();
    }
    Ok(BTreeMap::from([("rdf_codecs.rs".into(), out)]))
}

const RUNTIME: &str = r#"
fn rdf_retain_declared(attrs: &mut Value, declared: &[&str]) {
    if let Value::Object(map) = attrs {
        map.retain(|key, _| declared.contains(&key.as_str()));
    }
}
fn rdf_codec_error(mut error: Box<ContractError>) -> Box<ContractError> {
    if error.format.as_deref().is_none_or(|format| format == "json") {
        error.format = Some("rdf".into());
    }
    error
}
fn rdf_failure(id: &str, path: &str, detail: impl ToString) -> Box<ContractError> {
    Box::new(ContractError {
        reason: ErrorReason::InvalidDocument,
        model_id: Some(id.to_owned()),
        attribute: None,
        format: Some("rdf".into()),
        rule: None,
        location: path.to_owned(),
        klass: Some(id.to_owned()),
        detail: Some(detail.to_string()),
    })
}
"#;
