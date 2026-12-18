//! Plan registration, handle caching, and KV hydration/emission entries.
//!
//! Plans are registered under the tuple key
//! `(model_id, format, register, context_generation)`. The cache lives in a
//! module instance variable (`Lutaml::Native`'s `@plan_cache` Ruby Hash), so
//! the Ruby GC owns every cached `PlanHandle`; `PlanHandle` itself holds only
//! an `Arc<PlanEntry>` (an immutable Rust plan graph) and therefore holds no
//! Ruby `VALUE` that would need a TypedData mark hook. `clear_plans` clears
//! the cache, mirroring `GlobalContext.clear_caches` retiring stale plans.

use std::collections::{hash_map::DefaultHasher, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use lutaml_rs::executor::{
    ExecutionError, Executor, FieldValue, HydratedDocument, HydratedValue, ScalarValue,
};
use lutaml_rs::plan::{ChildMapPath, KvRow, PlanFormat, PlanGraph, PolymorphicMap};
use lutaml_rs::value::{ObjectMap, Value as Neutral};
use magnus::{prelude::*, typed_data::Obj, Error, Integer, RArray, RHash, Ruby, Symbol, Value};

use crate::convert::{neutral_to_ruby, ruby_string, ruby_to_neutral};
use crate::errors::{argument, native_error, unsupported_plan_shape};

/// The cache key for a registered plan handle.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PlanKey {
    pub(crate) model_id: String,
    pub(crate) format: PlanFormat,
    pub(crate) register: Option<String>,
    pub(crate) context_generation: i64,
}

/// The immutable payload held by a `PlanHandle`.
pub(crate) struct PlanEntry {
    pub(crate) key: PlanKey,
    pub(crate) graph: PlanGraph,
    pub(crate) root_plan_id: String,
}

/// A Ruby-wrapped plan handle.
///
/// The payload is pure Rust; no Ruby `VALUE` is stored, so no mark/compact
/// hook is required. The handle is cached in the Ruby-owned `@plan_cache`
/// Hash, which keeps it alive and updates its location across compaction.
#[magnus::wrap(class = "Lutaml::Native::PlanHandle", free_immediately)]
pub(crate) struct PlanHandle {
    pub(crate) entry: Arc<PlanEntry>,
}

impl PlanHandle {
    pub(crate) fn plan_id(&self) -> String {
        self.entry.root_plan_id.clone()
    }

    pub(crate) fn model_id(&self) -> String {
        self.entry.key.model_id.clone()
    }

    pub(crate) fn format(ruby: &Ruby, handle: &Self) -> Symbol {
        ruby.to_symbol(handle.entry.key.format.as_str())
    }

    pub(crate) fn register(&self) -> Option<String> {
        self.entry.key.register.clone()
    }

    pub(crate) fn context_generation(&self) -> i64 {
        self.entry.key.context_generation
    }

    pub(crate) fn plan_version(&self) -> u32 {
        self.entry.graph.plan_version
    }

    pub(crate) fn plan_count(&self) -> usize {
        self.entry.graph.plans.len()
    }

    pub(crate) fn key(ruby: &Ruby, handle: &Self) -> Result<RArray, Error> {
        cache_key(ruby, &handle.entry.key)
    }

    pub(crate) fn eq(&self, other: Value) -> bool {
        match Obj::<PlanHandle>::try_convert(other) {
            Ok(other) => Arc::ptr_eq(&self.entry, &other.entry),
            Err(_) => false,
        }
    }

    pub(crate) fn hash_value(ruby: &Ruby, handle: &Self) -> Integer {
        let mut hasher = DefaultHasher::new();
        handle.entry.key.hash(&mut hasher);
        ruby.integer_from_u64(hasher.finish())
    }

    pub(crate) fn to_s(&self) -> String {
        format!(
            "#<Lutaml::Native::PlanHandle model={} format={} register={} generation={} plan={}>",
            self.entry.key.model_id,
            self.entry.key.format.as_str(),
            self.entry
                .key
                .register
                .as_deref()
                .map(|value| format!("{value:?}"))
                .unwrap_or_else(|| "nil".to_owned()),
            self.entry.key.context_generation,
            self.entry.root_plan_id
        )
    }
}

fn plan_cache(ruby: &Ruby) -> Result<RHash, Error> {
    let native = crate::errors::native_module(ruby)?;
    native.ivar_get::<_, RHash>("@plan_cache")
}

fn cache_key(ruby: &Ruby, key: &PlanKey) -> Result<RArray, Error> {
    let array = ruby.ary_new_capa(4);
    array.push(ruby.str_new(&key.model_id))?;
    array.push(ruby.to_symbol(key.format.as_str()))?;
    match &key.register {
        Some(register) => array.push(ruby.str_new(register))?,
        None => array.push(ruby.qnil())?,
    }
    array.push(ruby.integer_from_i64(key.context_generation))?;
    Ok(array)
}

fn parse_format(ruby: &Ruby, value: Value) -> Result<PlanFormat, Error> {
    let text = ruby_string(ruby, value, "format")?;
    match text.to_ascii_lowercase().as_str() {
        "json" => Ok(PlanFormat::Json),
        "yaml" | "yml" => Ok(PlanFormat::Yaml),
        "xml" => Ok(PlanFormat::Xml),
        "toml" => Ok(PlanFormat::Toml),
        "hash" => Ok(PlanFormat::Hash),
        other => Err(argument(
            ruby,
            format!("unknown plan format {other:?}; expected json, yaml, xml, toml, or hash"),
        )),
    }
}

fn key_from_args(
    ruby: &Ruby,
    model_id: Value,
    format: Value,
    register: Value,
    context_generation: Value,
) -> Result<PlanKey, Error> {
    let model_id = ruby_string(ruby, model_id, "model_id")?;
    let format = parse_format(ruby, format)?;
    let register = if register.is_nil() {
        None
    } else {
        Some(ruby_string(ruby, register, "register")?)
    };
    let Some(integer) = Integer::from_value(context_generation) else {
        return Err(argument(ruby, "context_generation must be an Integer"));
    };
    let context_generation = integer
        .to_i64()
        .map_err(|_| argument(ruby, "context_generation is out of range"))?;
    Ok(PlanKey {
        model_id,
        format,
        register,
        context_generation,
    })
}

fn parse_plan(ruby: &Ruby, plan: Value) -> Result<PlanGraph, Error> {
    if let Some(text) = magnus::RString::from_value(plan) {
        let text = text
            .to_string()
            .map_err(|_| argument(ruby, "plan JSON is not valid UTF-8"))?;
        return crate::run_pure(|| PlanGraph::from_json(&text))
            .map_err(|error| argument(ruby, format!("invalid plan: {error}")));
    }
    let neutral = ruby_to_neutral(ruby, plan)?;
    if !matches!(neutral, Neutral::Object(_)) {
        return Err(argument(
            ruby,
            "plan must be a JSON String or a Hash-like plan graph",
        ));
    }
    crate::run_pure(|| PlanGraph::from_value(neutral.to_serde_json()))
        .map_err(|error| argument(ruby, format!("invalid plan: {error}")))
}

/// Select the root plan id of a graph for a registration key.
///
/// A candidate must match the envelope's `model`, `format`, and `register`.
/// Multiple candidates prefer an id equal to the model id or
/// `model@register`; an ambiguous or missing candidate is an error.
pub(crate) fn select_root_plan(graph: &PlanGraph, key: &PlanKey) -> Result<String, String> {
    let candidates: Vec<&String> = graph
        .plans
        .iter()
        .filter(|(_, plan)| {
            plan.model == key.model_id && plan.format == key.format && plan.register == key.register
        })
        .map(|(id, _)| id)
        .collect();
    match candidates.as_slice() {
        [] => Err(format!(
            "plan graph has no plan for model {:?}, format {}, register {}",
            key.model_id,
            key.format.as_str(),
            key.register
                .as_deref()
                .map(|value| format!("{value:?}"))
                .unwrap_or_else(|| "nil".to_owned())
        )),
        [one] => Ok((*one).clone()),
        many => {
            if let Some(id) = many.iter().find(|id| ***id == key.model_id) {
                return Ok((*id).clone());
            }
            if let Some(register) = &key.register {
                let compound = format!("{}@{}", key.model_id, register);
                if let Some(id) = many.iter().find(|id| ***id == compound) {
                    return Ok((*id).clone());
                }
            }
            Err(format!(
                "plan graph has {} plans matching model {:?}, format {}, register {:?}; cannot choose the root plan",
                many.len(),
                key.model_id,
                key.format.as_str(),
                key.register
            ))
        }
    }
}

pub(crate) fn register_plan(
    ruby: &Ruby,
    model_id: Value,
    format: Value,
    register: Value,
    context_generation: Value,
    plan: Value,
) -> Result<Obj<PlanHandle>, Error> {
    let key = key_from_args(ruby, model_id, format, register, context_generation)?;
    if !key.format.is_kv() {
        return Err(unsupported_plan_shape(
            ruby,
            "XML plans are not executable by this binding: capabilities omit xml_hydrate and xml_emit",
        ));
    }
    let graph = parse_plan(ruby, plan)?;
    let root_plan_id = select_root_plan(&graph, &key).map_err(|message| argument(ruby, message))?;
    let entry = Arc::new(PlanEntry {
        key: key.clone(),
        graph,
        root_plan_id,
    });
    let handle = ruby.obj_wrap(PlanHandle { entry });
    let cache = plan_cache(ruby)?;
    let cache_key = cache_key(ruby, &key)?;
    cache.aset(cache_key, handle)?;
    Ok(handle)
}

pub(crate) fn resolve_plan(
    ruby: &Ruby,
    model_id: Value,
    format: Value,
    register: Value,
    context_generation: Value,
) -> Result<Value, Error> {
    let key = key_from_args(ruby, model_id, format, register, context_generation)?;
    let cache = plan_cache(ruby)?;
    let cache_key = cache_key(ruby, &key)?;
    Ok(cache
        .get(cache_key)
        .unwrap_or_else(|| ruby.qnil().as_value()))
}

pub(crate) fn clear_plans(ruby: &Ruby) -> Result<usize, Error> {
    let cache = plan_cache(ruby)?;
    let count = cache.len();
    cache.clear()?;
    Ok(count)
}

pub(crate) fn plan_cache_size(ruby: &Ruby) -> Result<usize, Error> {
    Ok(plan_cache(ruby)?.len())
}

pub(crate) fn execution_error(ruby: &Ruby, error: &ExecutionError) -> Error {
    match error {
        ExecutionError::CyclicModel { .. } => {
            native_error(ruby, "CyclicModelError", error.to_string())
        }
        ExecutionError::Refusal(_)
        | ExecutionError::UnsupportedFormat { .. }
        | ExecutionError::LaneUnavailable { .. }
        | ExecutionError::Fallback { .. }
        | ExecutionError::UnsupportedRow { .. }
        | ExecutionError::CustomType { .. } => unsupported_plan_shape(ruby, error.to_string()),
        ExecutionError::Plan(_)
        | ExecutionError::UnknownPlan { .. }
        | ExecutionError::InvalidInput { .. }
        | ExecutionError::NonObjectDocument { .. }
        | ExecutionError::Cast { .. } => argument(ruby, error.to_string()),
    }
}

// ---- Attribute-keyed input -> wire document projection ----------------------
//
// `emit_kv` accepts the same attribute-keyed shape `hydrate_kv` returns (a
// Ruby Hash or an object exposing `to_hash`). The projection below inverts
// the plan mapping (attribute -> wire, nested model plans, child-map paths,
// unmapped merge) so the wire document can go through the crate's own
// `Executor::hydrate` + `Executor::emit` pair. That keeps emission casts,
// absent actions, render_nil policies, child-map transformation and cycle
// checks exactly those of the executor.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProjectionError {
    InvalidInput(String),
    UnsupportedShape(String),
}

fn value_to_key(value: &Neutral) -> String {
    match value {
        Neutral::String(text) => text.clone(),
        Neutral::Number(number) => number.clone(),
        Neutral::Bool(flag) => flag.to_string(),
        Neutral::Null => String::new(),
        other => other.to_json_string(),
    }
}

fn insert_nested_path(root: &mut ObjectMap, parts: &[String], value: Neutral) {
    if parts.is_empty() {
        return;
    }
    let mut current = root;
    for part in &parts[..parts.len() - 1] {
        if !matches!(current.get(part), Some(Neutral::Object(_))) {
            current.insert(part.clone(), Neutral::Object(ObjectMap::new()));
        }
        match current.get_mut(part) {
            Some(Neutral::Object(next)) => current = next,
            _ => return,
        }
    }
    current.insert(parts[parts.len() - 1].clone(), value);
}

fn object_map_from_ref(value: &Neutral) -> Result<&ObjectMap, ProjectionError> {
    value.as_object().ok_or_else(|| {
        ProjectionError::InvalidInput(
            "emit input must be an object keyed by attribute names".into(),
        )
    })
}

/// Project an attribute-keyed neutral object into a wire document.
pub(crate) fn project_attributes_to_wire(
    graph: &PlanGraph,
    root_plan_id: &str,
    input: &Neutral,
) -> Result<Neutral, ProjectionError> {
    let object = object_map_from_ref(input)?;
    let wire = project_object_to_wire(graph, root_plan_id, object)?;
    Ok(Neutral::Object(wire))
}

fn project_object_to_wire(
    graph: &PlanGraph,
    plan_id: &str,
    object: &ObjectMap,
) -> Result<ObjectMap, ProjectionError> {
    let plan = graph
        .plan(plan_id)
        .ok_or_else(|| ProjectionError::UnsupportedShape(format!("unknown plan {plan_id:?}")))?;
    let rows = plan.kv_rows().ok_or_else(|| {
        ProjectionError::UnsupportedShape(format!("plan {plan_id:?} has no key-value rows"))
    })?;
    let mut wire = ObjectMap::new();
    for row in rows {
        match row {
            KvRow::Unmapped { .. } => {}
            KvRow::Scalar {
                wire: wire_name,
                attribute,
                ..
            } => {
                if let Some(value) = object.get(attribute) {
                    wire.insert(wire_name.clone(), value.clone());
                }
            }
            KvRow::Model {
                wire: wire_name,
                attribute,
                plan: child_plan,
                polymorphic_map,
                collection,
                ..
            } => {
                if let Some(value) = object.get(attribute) {
                    let projected = project_model_value(
                        graph,
                        child_plan,
                        polymorphic_map.as_ref(),
                        *collection,
                        value,
                    )?;
                    wire.insert(wire_name.clone(), projected);
                }
            }
            KvRow::ChildMap {
                wire: wire_name,
                attribute,
                child_mappings,
                wire_names,
                paths,
                keys_only,
                attr_type,
                plan: row_plan,
                collection,
                ..
            } => {
                if let Some(value) = object.get(attribute) {
                    let projected = project_child_map_value(
                        graph,
                        *collection,
                        child_mappings,
                        wire_names,
                        paths,
                        *keys_only,
                        attr_type,
                        row_plan.as_deref(),
                        value,
                        plan_id,
                    )?;
                    wire.insert(wire_name.clone(), projected);
                }
            }
        }
    }
    // The catch-all target (`unmapped` envelope slot or inline row) holds
    // the extras collected during hydration; project them back at the root
    // with mapped rows winning on collisions.
    if let Some(unmapped) = plan.unmapped_row() {
        if let Some(Neutral::Object(extra)) = object.get(&unmapped.target) {
            for (key, value) in extra.entries() {
                if !unmapped.claimed.contains(key) && !wire.contains_key(key) {
                    wire.insert(key.clone(), value.clone());
                }
            }
        }
    }
    Ok(wire)
}

fn project_model_value(
    graph: &PlanGraph,
    declared: &str,
    polymorphic: Option<&PolymorphicMap>,
    collection: bool,
    value: &Neutral,
) -> Result<Neutral, ProjectionError> {
    if value.is_null() {
        return Ok(Neutral::Null);
    }
    if collection {
        if let Neutral::Array(items) = value {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(project_model_child(graph, declared, polymorphic, item)?);
            }
            return Ok(Neutral::Array(out));
        }
    }
    project_model_child(graph, declared, polymorphic, value)
}

fn find_wire_attribute(graph: &PlanGraph, plan_id: &str, wire: &str) -> Option<String> {
    graph
        .plan(plan_id)?
        .kv_rows()?
        .iter()
        .find_map(|row| (row.wire() == Some(wire)).then(|| row.attribute().map(str::to_owned))?)
}

fn discriminator_value(
    graph: &PlanGraph,
    declared: &str,
    polymorphic: &PolymorphicMap,
    object: &ObjectMap,
) -> Option<Neutral> {
    if let Some(value) = object.get(&polymorphic.discriminator) {
        return Some(value.clone());
    }
    let attribute = find_wire_attribute(graph, declared, &polymorphic.discriminator)?;
    object.get(&attribute).cloned()
}

fn discriminator_key(value: &Neutral) -> Option<String> {
    match value {
        Neutral::String(text) => Some(text.clone()),
        Neutral::Number(number) => Some(number.clone()),
        Neutral::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn resolve_model_plan_for_input(
    graph: &PlanGraph,
    declared: &str,
    polymorphic: Option<&PolymorphicMap>,
    object: &ObjectMap,
) -> Result<String, ProjectionError> {
    let Some(polymorphic) = polymorphic else {
        return Ok(declared.to_owned());
    };
    if let Some(value) = discriminator_value(graph, declared, polymorphic, object) {
        if let Some(key) = discriminator_key(&value) {
            if let Some(case_plan) = polymorphic.cases.get(&key) {
                return Ok(case_plan.clone());
            }
        }
    }
    if let Some(fallthrough) = &polymorphic.fallthrough {
        return Ok(fallthrough.clone());
    }
    Err(ProjectionError::UnsupportedShape(format!(
        "polymorphic discriminator {:?} did not resolve to a plan",
        polymorphic.discriminator
    )))
}

fn project_model_child(
    graph: &PlanGraph,
    declared: &str,
    polymorphic: Option<&PolymorphicMap>,
    value: &Neutral,
) -> Result<Neutral, ProjectionError> {
    if value.is_null() {
        return Ok(Neutral::Null);
    }
    let Some(object) = value.as_object() else {
        // Let the executor report its non-object model fallback.
        return Ok(value.clone());
    };
    let child_plan = resolve_model_plan_for_input(graph, declared, polymorphic, object)?;
    let mut projected = project_object_to_wire(graph, &child_plan, object)?;
    if let Some(polymorphic) = polymorphic {
        if !projected.contains_key(&polymorphic.discriminator) {
            if let Some(value) = discriminator_value(graph, declared, polymorphic, object) {
                projected.insert(polymorphic.discriminator.clone(), value);
            }
        }
    }
    Ok(Neutral::Object(projected))
}

fn resolve_child_map_plan(
    graph: &PlanGraph,
    attr_type: &str,
    row_plan: Option<&str>,
    owner: &str,
) -> Result<String, ProjectionError> {
    if let Some(plan_id) = row_plan {
        if graph.plan(plan_id).is_some() {
            return Ok(plan_id.to_owned());
        }
        return Err(ProjectionError::UnsupportedShape(format!(
            "child_map row in plan {owner:?} references unknown plan {plan_id:?}"
        )));
    }
    if !attr_type.is_empty() && graph.plan(attr_type).is_some() {
        return Ok(attr_type.to_owned());
    }
    Err(ProjectionError::UnsupportedShape(format!(
        "child_map row in plan {owner:?} carries no nested plan reference"
    )))
}

#[allow(clippy::too_many_arguments)]
fn project_child_map_value(
    graph: &PlanGraph,
    collection: bool,
    child_mappings: &std::collections::BTreeMap<String, ChildMapPath>,
    wire_names: &std::collections::BTreeMap<String, String>,
    paths: &std::collections::BTreeMap<String, ChildMapPath>,
    keys_only: bool,
    attr_type: &str,
    row_plan: Option<&str>,
    value: &Neutral,
    owner: &str,
) -> Result<Neutral, ProjectionError> {
    if value.is_null() {
        return Ok(Neutral::Null);
    }
    if !collection {
        return Err(ProjectionError::UnsupportedShape(format!(
            "plan {owner:?}: singular child_map row"
        )));
    }
    let items = value.as_array().ok_or_else(|| {
        ProjectionError::InvalidInput(
            "child_map attribute value must be an Array of child attribute hashes".into(),
        )
    })?;
    let child_plan_id = resolve_child_map_plan(graph, attr_type, row_plan, owner)?;
    let mut out = ObjectMap::new();
    for item in items {
        if item.is_null() {
            continue;
        }
        let object = item.as_object().ok_or_else(|| {
            ProjectionError::InvalidInput("child_map entries must be child attribute hashes".into())
        })?;
        let projected = project_object_to_wire(graph, &child_plan_id, object)?;
        let mut key: Option<String> = None;
        let mut key_wire: Option<String> = None;
        let mut direct: Option<Neutral> = None;
        let mut path_map = ObjectMap::new();
        let mut mapped_wires = BTreeSet::new();
        for (attr_name, path) in child_mappings {
            let wire = wire_names
                .get(attr_name)
                .cloned()
                .unwrap_or_else(|| attr_name.clone());
            mapped_wires.insert(wire.clone());
            let effective_path = paths.get(attr_name).unwrap_or(path);
            let Some(attr_value) = projected.get(&wire) else {
                continue;
            };
            match effective_path {
                ChildMapPath::Key => {
                    key = Some(value_to_key(attr_value));
                    key_wire = Some(wire);
                }
                ChildMapPath::Value => {
                    direct = Some(attr_value.clone());
                }
                ChildMapPath::Path(parts) => {
                    if parts.is_empty() {
                        direct = Some(attr_value.clone());
                    } else {
                        insert_nested_path(&mut path_map, parts, attr_value.clone());
                    }
                }
            }
        }
        let child_value = if keys_only {
            let mut remaining = ObjectMap::new();
            for (wire_key, wire_value) in projected.entries() {
                if key_wire.as_deref() == Some(wire_key.as_str()) || mapped_wires.contains(wire_key)
                {
                    continue;
                }
                remaining.insert(wire_key.clone(), wire_value.clone());
            }
            if remaining.is_empty() {
                Neutral::Null
            } else {
                Neutral::Object(remaining)
            }
        } else if let Some(direct) = direct {
            direct
        } else if path_map.is_empty() {
            Neutral::Null
        } else {
            Neutral::Object(path_map)
        };
        out.insert(key.unwrap_or_default(), child_value);
    }
    Ok(Neutral::Object(out))
}

// ---- Hydration ---------------------------------------------------------------

fn model_to_ruby(ruby: &Ruby, document: &HydratedDocument, node: usize) -> Result<Value, Error> {
    let hash = ruby.hash_new();
    for (attribute, field) in &document.node(node).fields {
        match field {
            FieldValue::Absent => {}
            FieldValue::Null => {
                hash.aset(ruby.to_symbol(attribute), ruby.qnil().as_value())?;
            }
            FieldValue::Value(value) => {
                let converted = hydrated_value_to_ruby(ruby, document, value)?;
                hash.aset(ruby.to_symbol(attribute), converted)?;
            }
        }
    }
    Ok(hash.as_value())
}

fn hydrated_value_to_ruby(
    ruby: &Ruby,
    document: &HydratedDocument,
    value: &HydratedValue,
) -> Result<Value, Error> {
    match value {
        HydratedValue::Null => Ok(ruby.qnil().as_value()),
        HydratedValue::Scalar(ScalarValue::Boolean(flag)) => Ok(if *flag {
            ruby.qtrue().as_value()
        } else {
            ruby.qfalse().as_value()
        }),
        HydratedValue::Scalar(ScalarValue::Text { builtin, value }) => {
            crate::convert::scalar_text_to_ruby(ruby, builtin, value)
        }
        HydratedValue::Array(items) => {
            let array = ruby.ary_new_capa(items.len());
            for item in items {
                array.push(hydrated_value_to_ruby(ruby, document, item)?)?;
            }
            Ok(array.as_value())
        }
        HydratedValue::Raw(value) => neutral_to_ruby(ruby, value),
        HydratedValue::Model(node) => model_to_ruby(ruby, document, *node),
    }
}

fn hydrate_document(
    ruby: &Ruby,
    entry: &PlanEntry,
    input: Value,
) -> Result<HydratedDocument, Error> {
    let executor = Executor::new();
    if let Some(text) = magnus::RString::from_value(input) {
        let text = text
            .to_string()
            .map_err(|_| argument(ruby, "hydrate input JSON is not valid UTF-8"))?;
        crate::run_pure(|| executor.hydrate_json(&entry.graph, &entry.root_plan_id, &text))
    } else {
        let neutral = ruby_to_neutral(ruby, input)?;
        crate::run_pure(|| executor.hydrate(&entry.graph, &entry.root_plan_id, &neutral))
    }
    .map_err(|error| execution_error(ruby, &error))
}

fn check_arity(
    ruby: &Ruby,
    args: &[Value],
    min: usize,
    max: usize,
    name: &str,
) -> Result<(), Error> {
    if args.len() < min || args.len() > max {
        return Err(argument(
            ruby,
            format!(
                "{name}: expected {min}..={max} arguments, got {}",
                args.len()
            ),
        ));
    }
    Ok(())
}

fn optional_register(ruby: &Ruby, value: Value) -> Result<Option<String>, Error> {
    if value.is_nil() {
        return Ok(None);
    }
    Ok(Some(ruby_string(ruby, value, "register")?))
}

fn model_class_and_register(
    ruby: &Ruby,
    args: &[Value],
) -> Result<(Option<Value>, Option<String>), Error> {
    let mut model_class = None;
    let mut register = None;
    let mut index = 2;
    if let Some(value) = args.get(index).copied() {
        if value.is_nil() {
            index += 1;
        } else if let Some(hash) = RHash::from_value(value) {
            let model_key = ruby.to_symbol("model");
            let model_class_key = ruby.to_symbol("model_class");
            let register_key = ruby.to_symbol("register");
            if hash.get(model_key).is_some()
                || hash.get(model_class_key).is_some()
                || hash.get(register_key).is_some()
            {
                model_class = hash
                    .get(model_key)
                    .or_else(|| hash.get(model_class_key))
                    .filter(|value| !value.is_nil());
                if let Some(value) = hash.get(register_key) {
                    register = optional_register(ruby, value)?;
                }
                index = args.len();
            } else {
                model_class = Some(value);
                index += 1;
            }
        } else {
            model_class = Some(value);
            index += 1;
        }
    }
    if let Some(value) = args.get(index).copied() {
        if let Some(hash) = RHash::from_value(value) {
            if let Some(register_value) = hash.get(ruby.to_symbol("register")) {
                register = optional_register(ruby, register_value)?;
            }
        } else {
            register = optional_register(ruby, value)?;
        }
    }
    Ok((model_class, register))
}

/// Hydrate a JSON string or Ruby Hash through a registered plan handle.
///
/// With no model class argument, returns a Ruby Hash keyed by attribute
/// Symbols: explicit `nil` values are present as `key => nil`, while absent
/// (`skip`) fields are omitted. Passing a model class (or `model:` option)
/// constructs real Ruby model instances through the construction seam.
pub(crate) fn hydrate_kv(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    check_arity(ruby, args, 2, 4, "hydrate_kv")?;
    let handle = Obj::<PlanHandle>::try_convert(args[0])?;
    let input = args[1];
    let (model_class, register) = model_class_and_register(ruby, args)?;
    let hydrated = hydrate_document(ruby, &handle.entry, input)?;
    if let Some(model_class) = model_class {
        crate::host::hydrate_models(
            ruby,
            &handle.entry,
            &hydrated,
            model_class,
            register.as_deref(),
        )
    } else {
        model_to_ruby(ruby, &hydrated, hydrated.root)
    }
}

/// Explicit alias for the host-object hydration entry.
pub(crate) fn hydrate_models(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    check_arity(ruby, args, 3, 4, "hydrate_models")?;
    hydrate_kv(ruby, args)
}

// ---- Emission ----------------------------------------------------------------

fn emit_from_attributes(ruby: &Ruby, handle: &PlanHandle, input: Value) -> Result<Neutral, Error> {
    let neutral = ruby_to_neutral(ruby, input)?;
    let entry = handle.entry.clone();
    let wire =
        crate::run_pure(|| project_attributes_to_wire(&entry.graph, &entry.root_plan_id, &neutral))
            .map_err(|error| match error {
                ProjectionError::InvalidInput(message) => argument(ruby, message),
                ProjectionError::UnsupportedShape(message) => unsupported_plan_shape(ruby, message),
            })?;
    let executor = Executor::new();
    crate::run_pure(|| {
        let hydrated = executor.hydrate(&entry.graph, &entry.root_plan_id, &wire)?;
        executor.emit(&entry.graph, &entry.root_plan_id, &hydrated)
    })
    .map_err(|error| execution_error(ruby, &error))
}

fn emit_arguments(
    ruby: &Ruby,
    args: &[Value],
    name: &str,
) -> Result<(Obj<PlanHandle>, Value, Option<PlanFormat>), Error> {
    check_arity(ruby, args, 2, 3, name)?;
    let handle = Obj::<PlanHandle>::try_convert(args[0])?;
    let input = args[1];
    let mut format = None;
    if let Some(value) = args.get(2).copied() {
        if !value.is_nil() {
            if let Some(hash) = RHash::from_value(value) {
                if let Some(format_value) = hash.get(ruby.to_symbol("format")) {
                    if !format_value.is_nil() {
                        format = Some(parse_format(ruby, format_value)?);
                    }
                }
            } else {
                format = Some(parse_format(ruby, value)?);
            }
        }
    }
    Ok((handle, input, format))
}

fn emit_wire(
    ruby: &Ruby,
    handle: Obj<PlanHandle>,
    input: Value,
    format: Option<PlanFormat>,
    json_text: bool,
) -> Result<Neutral, Error> {
    if crate::host::is_model_instance(ruby, input) {
        let effective = format
            .or_else(|| {
                if json_text {
                    Some(PlanFormat::Json)
                } else {
                    handle
                        .entry
                        .graph
                        .plan(&handle.entry.root_plan_id)
                        .map(|plan| plan.format)
                }
            })
            .unwrap_or(handle.entry.key.format);
        crate::host::emit_model(ruby, &handle.entry, input, effective)
    } else {
        emit_from_attributes(ruby, &handle, input)
    }
}

/// Emit a Ruby Hash / `to_hash` object or a real Ruby model instance through
/// the plan, returning a Ruby Hash with String wire keys.
pub(crate) fn emit_kv(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    let (handle, input, format) = emit_arguments(ruby, args, "emit_kv")?;
    let emitted = emit_wire(ruby, handle, input, format, false)?;
    neutral_to_ruby(ruby, &emitted)
}

/// Emit a Ruby Hash / `to_hash` object or a real Ruby model instance through
/// the plan, returning the exact JSON text (number spellings preserved
/// verbatim).
pub(crate) fn emit_kv_json(ruby: &Ruby, args: &[Value]) -> Result<String, Error> {
    let (handle, input, format) = emit_arguments(ruby, args, "emit_kv_json")?;
    let emitted = emit_wire(ruby, handle, input, format, true)?;
    Ok(crate::run_pure(|| emitted.to_json_string()))
}

/// Explicit alias for the host-object emission entry.
pub(crate) fn emit_models(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    emit_kv(ruby, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_graph() -> PlanGraph {
        let wire = r#"{
          "plan_version": 1,
          "plans": {
            "node@default": {
              "plan_version": 1,
              "format": "json",
              "model": "Node",
              "register": "default",
              "rows": [
                {"kind":"scalar","wire":"name","attribute":"name","type":"string","absent_action":"set"},
                {"kind":"model","wire":"child","attribute":"child","plan":"node@default","absent_action":"set"},
                {"kind":"model","wire":"children","attribute":"children","plan":"node@default","collection":true,"absent_action":"set","empty_collection_default":true}
              ],
              "unmapped": null
            }
          }
        }"#;
        PlanGraph::from_json(wire).unwrap()
    }

    fn key(model: &str, format: PlanFormat, register: Option<&str>) -> PlanKey {
        PlanKey {
            model_id: model.to_owned(),
            format,
            register: register.map(str::to_owned),
            context_generation: 1,
        }
    }

    #[test]
    fn root_plan_selection_matches_model_format_and_register() {
        let graph = node_graph();
        assert_eq!(
            select_root_plan(&graph, &key("Node", PlanFormat::Json, Some("default"))).unwrap(),
            "node@default"
        );
        assert!(select_root_plan(&graph, &key("Node", PlanFormat::Json, None)).is_err());
        assert!(select_root_plan(&graph, &key("Node", PlanFormat::Hash, Some("default"))).is_err());
        assert!(
            select_root_plan(&graph, &key("Other", PlanFormat::Json, Some("default"))).is_err()
        );
    }

    #[test]
    fn projection_maps_attributes_to_wire_names_and_nested_models() {
        let graph = node_graph();
        let input = Neutral::object([
            ("name", Neutral::string("root")),
            ("child", Neutral::object([("name", Neutral::string("c"))])),
            (
                "children",
                Neutral::array([Neutral::object([("name", Neutral::string("a"))])]),
            ),
        ]);
        let wire = project_attributes_to_wire(&graph, "node@default", &input).unwrap();
        assert_eq!(
            wire,
            Neutral::object([
                ("name", Neutral::string("root")),
                ("child", Neutral::object([("name", Neutral::string("c"))])),
                (
                    "children",
                    Neutral::array([Neutral::object([("name", Neutral::string("a"))])]),
                ),
            ])
        );
    }

    #[test]
    fn projection_uses_wire_aliases_and_unmapped_targets() {
        let wire = r#"{
          "plan_version": 1,
          "plans": {
            "alias": {
              "plan_version": 1, "format": "json", "model": "Alias", "register": null,
              "rows": [
                {"kind":"scalar","wire":"fullName","attribute":"full_name","type":"string","absent_action":"skip"},
                {"kind":"scalar","wire":"known","attribute":"known","type":"string","absent_action":"skip"}
              ],
              "unmapped": {"target":"extra","claimed":["fullName","known"]}
            }
          }
        }"#;
        let graph = PlanGraph::from_json(wire).unwrap();
        let input = Neutral::object([
            ("full_name", Neutral::string("A")),
            ("known", Neutral::string("k")),
            (
                "extra",
                Neutral::object([("other", Neutral::Number("1.50".into()))]),
            ),
        ]);
        let projected = project_attributes_to_wire(&graph, "alias", &input).unwrap();
        assert_eq!(
            projected,
            Neutral::object([
                ("fullName", Neutral::string("A")),
                ("known", Neutral::string("k")),
                ("other", Neutral::Number("1.50".into())),
            ])
        );
    }

    #[test]
    fn projection_inverts_child_map_attribute_rows() {
        let wire = r#"{
          "plan_version": 1,
          "plans": {
            "schema": {
              "plan_version": 1, "format": "json", "model": "Schema", "register": null,
              "rows": [
                {"kind":"scalar","wire":"id","attribute":"id","type":"string","absent_action":"set"},
                {"kind":"scalar","wire":"name","attribute":"name","type":"string","absent_action":"set"},
                {"kind":"scalar","wire":"path","attribute":"path","type":"string","absent_action":"set"}
              ],
              "unmapped": null
            },
            "schemas": {
              "plan_version": 1, "format": "json", "model": "Schemas", "register": null,
              "rows": [
                {
                  "kind": "child_map", "wire": "schemas", "attribute": "schemas",
                  "child_mappings": {"id":"key","name":["path","name"],"path":["path","link"]},
                  "wire_names": {"id":"id","name":"name","path":"path"},
                  "paths": {"id":"key","name":["path","name"],"path":["path","link"]},
                  "keys_only": false, "attr_type": "Schema", "plan": "schema",
                  "collection": true, "absent_action": "skip"
                }
              ],
              "unmapped": null
            }
          }
        }"#;
        let graph = PlanGraph::from_json(wire).unwrap();
        let input = Neutral::object([(
            "schemas",
            Neutral::array([Neutral::object([
                ("id", Neutral::string("sch1")),
                ("name", Neutral::string("one")),
                ("path", Neutral::string("https://one")),
            ])]),
        )]);
        let projected = project_attributes_to_wire(&graph, "schemas", &input).unwrap();
        assert_eq!(
            projected,
            Neutral::object([(
                "schemas",
                Neutral::object([(
                    "sch1",
                    Neutral::object([(
                        "path",
                        Neutral::object([
                            ("name", Neutral::string("one")),
                            ("link", Neutral::string("https://one")),
                        ])
                    )])
                )])
            )])
        );
    }
}
