//! Host-object seam: construct real Ruby model instances from a hydrated
//! plan document and lower real Ruby model instances back through the plan
//! emission pipeline.
//!
//! Hydration follows the Ruby construction seam exactly: standard classes
//! allocate through `allocate_for_walk` (which runs a custom `initialize`
//! against the compiled walk seed), classes overriding `self.new` construct
//! through their real constructor with keyword attributes (`#1596`), frozen
//! children skip `lutaml_parent`/`lutaml_root` wiring, and absent rows never
//! clobber a value a present sibling alias hydrated (`#1603`).
//!
//! Emission reads the instance's attributes through the plan rows, applies
//! the Ruby type serialization seam (including a Hash-type subclass's own
//! `serialize`, `#1595`), detects model cycles by identity before the plan
//! emitter runs (`#1303`), and surfaces non-finite Floats / invalid UTF-8 as
//! `JSON::GeneratorError` on JSON emission (`#1592`).

use std::collections::{BTreeSet, HashSet};

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::{
    Executor, FieldValue, HydratedDocument, HydratedModel, HydratedValue, NodeId, ScalarValue,
};
use lutaml_rs::plan::{KvRow, PlanFormat, PlanGraph};
use lutaml_rs::value::Value as Neutral;
use magnus::{
    prelude::*, Error, Float, Integer, KwArgs, RArray, RClass, RHash, RModule, RString, Ruby,
    Symbol, Value,
};

use crate::convert::{neutral_to_ruby, ruby_string, ruby_wire_to_neutral, scalar_text_to_ruby};
use crate::errors::{argument, json_generator_error, native_error};
use crate::plan_api::PlanEntry;

// ---- Ruby constant / error helpers -----------------------------------------

fn lookup_constant(ruby: &Ruby, name: &str) -> Option<Value> {
    ruby.class_object()
        .const_get::<_, Value>(name)
        .ok()
        .filter(|value| !value.is_nil())
}

fn nested_constant(ruby: &Ruby, path: &[&str]) -> Option<Value> {
    let mut current = lookup_constant(ruby, path.first()?)?;
    for name in &path[1..] {
        let module = RModule::try_convert(current).ok()?;
        current = module.const_get::<_, Value>(*name).ok()?;
    }
    Some(current)
}

fn cyclic_error(ruby: &Ruby, class_name: &str) -> Error {
    native_error(
        ruby,
        "CyclicModelError",
        format!("cyclic model graph: a {class_name} instance is reachable from itself"),
    )
}

fn model_serialize_module(ruby: &Ruby) -> Option<RModule> {
    let value = nested_constant(ruby, &["Lutaml", "Model", "Serialize"])?;
    RModule::try_convert(value).ok()
}

pub(crate) fn is_model_instance(ruby: &Ruby, value: Value) -> bool {
    model_serialize_module(ruby).is_some_and(|module| value.is_kind_of(module))
}

fn class_name_of(_ruby: &Ruby, value: Value) -> String {
    value
        .class()
        .funcall::<_, _, Value>("to_s", ())
        .ok()
        .and_then(|name| name.funcall::<_, _, String>("to_s", ()).ok())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Object".to_owned())
}

fn object_identity(ruby: &Ruby, value: Value) -> Result<u64, Error> {
    let id: Value = value.funcall("object_id", ())?;
    let integer = Integer::from_value(id)
        .ok_or_else(|| argument(ruby, "object_id did not return an Integer"))?;
    integer.to_u64()
}

// ---- Ruby object inspection ------------------------------------------------

fn resolve_register(_ruby: &Ruby, class_value: Value, raw: Value) -> Result<Value, Error> {
    match class_value.check_funcall::<_, _, Value>("extract_register_id", (raw,)) {
        Some(result) => result,
        None => Ok(raw),
    }
}

fn register_value(ruby: &Ruby, register: Option<&str>) -> Value {
    match register {
        Some(name) => ruby.to_symbol(name).as_value(),
        None => ruby.qnil().as_value(),
    }
}

fn constructs_through_custom_new(ruby: &Ruby, class_value: Value) -> Result<bool, Error> {
    if let Some(result) =
        class_value.check_funcall::<_, _, bool>("constructs_through_custom_new?", ())
    {
        return result;
    }
    let through_initialize =
        match class_value.check_funcall::<_, _, bool>("constructs_through_initialize?", ()) {
            Some(result) => result?,
            None => false,
        };
    if through_initialize {
        return Ok(false);
    }
    let new_method: Value = class_value.funcall("method", (ruby.to_symbol("new"),))?;
    let owner: Value = new_method.funcall("owner", ())?;
    Ok(!owner.equal(ruby.class_class())?)
}

fn attribute_type(
    ruby: &Ruby,
    class_value: Value,
    register: Value,
    attribute: &str,
) -> Result<Option<Value>, Error> {
    let attributes = match class_value.check_funcall::<_, _, Value>("attributes", (register,)) {
        Some(result) => result?,
        None => return Ok(None),
    };
    let Some(hash) = RHash::from_value(attributes) else {
        return Ok(None);
    };
    let key = ruby.to_symbol(attribute);
    let Some(attribute_value) = hash.get(key) else {
        return Ok(None);
    };
    let type_value: Value = match attribute_value.funcall("type", (register,)) {
        Ok(value) => value,
        Err(_) => return Ok(None),
    };
    if RClass::try_convert(type_value).is_ok() {
        Ok(Some(type_value))
    } else {
        Ok(None)
    }
}

fn resolve_class_for_plan(
    ruby: &Ruby,
    parent_class: Option<Value>,
    register: Value,
    attribute: Option<&str>,
    plan_model: &str,
) -> Result<Option<Value>, Error> {
    if let (Some(class_value), Some(attribute)) = (parent_class, attribute) {
        if let Some(found) = attribute_type(ruby, class_value, register, attribute)? {
            return Ok(Some(found));
        }
    }
    Ok(lookup_constant(ruby, plan_model))
}

fn model_children(node: &HydratedModel) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack: Vec<&HydratedValue> = Vec::new();
    for (_, field) in &node.fields {
        if let FieldValue::Value(value) = field {
            stack.push(value);
        }
    }
    while let Some(value) = stack.pop() {
        match value {
            HydratedValue::Model(id) => out.push(*id),
            HydratedValue::Array(items) => stack.extend(items.iter().rev()),
            _ => {}
        }
    }
    out.reverse();
    out
}

fn postorder(document: &HydratedDocument) -> Vec<NodeId> {
    let mut order = Vec::with_capacity(document.nodes.len());
    let mut visited: HashSet<NodeId> = HashSet::new();
    let mut stack = vec![(document.root, false)];
    while let Some((node, expanded)) = stack.pop() {
        if expanded {
            order.push(node);
            continue;
        }
        if !visited.insert(node) {
            continue;
        }
        stack.push((node, true));
        for child in model_children(document.node(node)) {
            if !visited.contains(&child) {
                stack.push((child, false));
            }
        }
    }
    order
}

// ---- Hydration: hydrated document -> real Ruby model instances ------------

fn hydrated_value_to_host(
    ruby: &Ruby,
    built: RArray,
    value: &HydratedValue,
) -> Result<Value, Error> {
    enum Action<'a> {
        Visit(&'a HydratedValue),
        BuildArray(usize),
    }
    let results = ruby.ary_new();
    let mut actions = vec![Action::Visit(value)];
    while let Some(action) = actions.pop() {
        match action {
            Action::Visit(value) => match value {
                HydratedValue::Null => results.push(ruby.qnil().as_value())?,
                HydratedValue::Scalar(ScalarValue::Boolean(flag)) => {
                    results.push(if *flag {
                        ruby.qtrue().as_value()
                    } else {
                        ruby.qfalse().as_value()
                    })?;
                }
                HydratedValue::Scalar(ScalarValue::Text { builtin, value }) => {
                    let converted = scalar_text_to_ruby(ruby, builtin, value)?;
                    results.push(converted)?;
                }
                HydratedValue::Array(items) => {
                    actions.push(Action::BuildArray(items.len()));
                    for item in items.iter().rev() {
                        actions.push(Action::Visit(item));
                    }
                }
                HydratedValue::Raw(value) => {
                    let converted = neutral_to_ruby(ruby, value)?;
                    results.push(converted)?;
                }
                HydratedValue::Model(id) => {
                    let value = built.entry::<Value>(*id as isize)?;
                    if value.is_nil() {
                        return Err(argument(ruby, "hydrated child was not constructed"));
                    }
                    results.push(value)?;
                }
            },
            Action::BuildArray(len) => {
                let start = results.len() - len;
                let array = ruby.ary_new_capa(len);
                for index in start..results.len() {
                    let item: Value = results.entry(index as isize)?;
                    array.push(item)?;
                }
                results.resize(start)?;
                results.push(array.as_value())?;
            }
        }
    }
    results.entry(0)
}

fn wire_child_links(
    built: RArray,
    node: &HydratedModel,
    instance: Value,
    root: Value,
) -> Result<(), Error> {
    for child_id in model_children(node) {
        let child = built.entry::<Value>(child_id as isize)?;
        if child.is_nil() {
            continue;
        }
        if child.funcall::<_, _, bool>("frozen?", ())? {
            continue;
        }
        // Navigation metadata is added by the framework on Serialize models;
        // check before writing so non-Serialize hosts are left untouched.
        if let Some(result) = child.check_funcall::<_, _, Value>("lutaml_parent=", (instance,)) {
            result?;
        } else {
            continue;
        }
        if let Some(result) = child.check_funcall::<_, _, Value>("lutaml_root", ()) {
            let current_root = result?;
            if current_root.is_nil() {
                if let Some(result) = child.check_funcall::<_, _, Value>("lutaml_root=", (root,)) {
                    result?;
                }
            }
        }
    }
    Ok(())
}

/// Construct real Ruby model instances for a hydrated plan document.
pub(crate) fn hydrate_models(
    ruby: &Ruby,
    entry: &PlanEntry,
    document: &HydratedDocument,
    model_class: Value,
    register: Option<&str>,
) -> Result<Value, Error> {
    let root_class = RClass::try_convert(model_class)
        .map_err(|_| argument(ruby, "model_class must be a Class"))?;
    let node_count = document.nodes.len();
    if node_count == 0 {
        return Err(argument(ruby, "hydrated document has no nodes"));
    }
    let classes = ruby.ary_new_capa(node_count);
    for _ in 0..node_count {
        classes.push(ruby.qnil())?;
    }
    let mut registers: Vec<Option<String>> = vec![None; node_count];
    let mut visited = vec![false; node_count];
    classes.store(document.root as isize, root_class)?;
    registers[document.root] = entry
        .key
        .register
        .clone()
        .or_else(|| register.map(str::to_owned));
    visited[document.root] = true;
    let mut stack = vec![document.root];
    while let Some(node_id) = stack.pop() {
        let node = document.node(node_id);
        let class_value = classes.entry::<Value>(node_id as isize)?;
        let node_register = registers[node_id]
            .clone()
            .or_else(|| entry.key.register.clone())
            .or_else(|| register.map(str::to_owned));
        let register_val = resolve_register(
            ruby,
            class_value,
            register_value(ruby, node_register.as_deref()),
        )?;
        let Some(plan) = entry.graph.plan(&node.plan_id) else {
            return Err(argument(
                ruby,
                format!("plan {:?} is not present in the plan graph", node.plan_id),
            ));
        };
        let Some(rows) = plan.kv_rows() else {
            return Err(argument(ruby, "plan has no key-value rows"));
        };
        for (attribute, field) in &node.fields {
            let FieldValue::Value(value) = field else {
                continue;
            };
            let row = rows
                .iter()
                .find(|row| row.attribute() == Some(attribute.as_str()));
            for child_id in collect_field_model_ids(value) {
                if visited[child_id] {
                    continue;
                }
                let child_node = document.node(child_id);
                let Some(child_plan) = entry.graph.plan(&child_node.plan_id) else {
                    return Err(argument(
                        ruby,
                        format!(
                            "plan {:?} is not present in the plan graph",
                            child_node.plan_id
                        ),
                    ));
                };
                let child_class = match row {
                    Some(KvRow::Model {
                        polymorphic_map, ..
                    }) if polymorphic_map.is_some() => {
                        resolve_class_for_plan(ruby, None, register_val, None, &child_plan.model)?
                    }
                    _ => resolve_class_for_plan(
                        ruby,
                        Some(class_value),
                        register_val,
                        Some(attribute.as_str()),
                        &child_plan.model,
                    )?,
                }
                .ok_or_else(|| {
                    argument(
                        ruby,
                        format!(
                            "cannot resolve model class for child plan {:?} (model {:?})",
                            child_node.plan_id, child_plan.model
                        ),
                    )
                })?;
                classes.store(child_id as isize, child_class)?;
                registers[child_id] = match row {
                    Some(KvRow::Model { child_register, .. }) => child_register.clone(),
                    _ => None,
                };
                visited[child_id] = true;
                stack.push(child_id);
            }
        }
    }

    let built = ruby.ary_new_capa(node_count);
    for _ in 0..node_count {
        built.push(ruby.qnil())?;
    }

    for node_id in postorder(document) {
        let node = document.node(node_id);
        let class_value = classes.entry::<Value>(node_id as isize)?;
        if class_value.is_nil() {
            return Err(argument(
                ruby,
                format!("model class for node {node_id} was not resolved"),
            ));
        }
        let Some(plan) = entry.graph.plan(&node.plan_id) else {
            return Err(argument(
                ruby,
                format!("plan {:?} is not present in the plan graph", node.plan_id),
            ));
        };
        let unmapped_target = plan.unmapped_row().map(|row| row.target);
        let node_register = registers[node_id]
            .clone()
            .or_else(|| entry.key.register.clone())
            .or_else(|| register.map(str::to_owned));
        let raw_register = register_value(ruby, node_register.as_deref());
        let effective_register = resolve_register(ruby, class_value, raw_register)?;
        let custom_new = constructs_through_custom_new(ruby, class_value)?;

        let instance = if custom_new {
            let attrs = ruby.hash_new();
            for (attribute, field) in &node.fields {
                if matches!(field, FieldValue::Absent) {
                    continue;
                }
                let is_unmapped = unmapped_target.as_deref() == Some(attribute.as_str());
                if !node.is_present(attribute) && !is_unmapped {
                    // Absent rows are constructor-owned on the custom-new seam.
                    continue;
                }
                let converted = match field {
                    FieldValue::Absent => continue,
                    FieldValue::Null => ruby.qnil().as_value(),
                    FieldValue::Value(value) => hydrated_value_to_host(ruby, built, value)?,
                };
                attrs.aset(ruby.to_symbol(attribute), converted)?;
            }
            if !effective_register.is_nil() {
                attrs.aset(ruby.to_symbol("lutaml_register"), effective_register)?;
            }
            class_value.funcall::<_, _, Value>("new", (KwArgs(attrs),))?
        } else {
            let instance: Value =
                class_value.funcall("allocate_for_walk", (effective_register,))?;
            for (attribute, field) in &node.fields {
                let converted = match field {
                    FieldValue::Absent => continue,
                    FieldValue::Null => ruby.qnil().as_value(),
                    FieldValue::Value(value) => hydrated_value_to_host(ruby, built, value)?,
                };
                let is_unmapped = unmapped_target.as_deref() == Some(attribute.as_str());
                if !node.is_present(attribute) && !is_unmapped {
                    // Absent-alias mark guard (#1603): a sibling alias row (or
                    // a custom constructor) that set the attribute owns it; the
                    // absent spelling must not clobber it with the default.
                    let using_default = match instance
                        .check_funcall::<_, _, bool>("using_default?", (ruby.to_symbol(attribute),))
                    {
                        Some(result) => result?,
                        None => true,
                    };
                    if !using_default {
                        continue;
                    }
                }
                let setter = format!("{attribute}=");
                instance.funcall::<_, _, Value>(setter.as_str(), (converted,))?;
            }
            instance
        };

        built.store(node_id as isize, instance)?;
    }

    let root = built.entry::<Value>(document.root as isize)?;
    if root.is_nil() {
        return Err(argument(ruby, "root model instance was not constructed"));
    }
    // Wire parent/root links after every instance exists so a deep chain's
    // descendants all receive the document root rather than the intermediate
    // ancestor that happened to be constructed first in post-order.
    for node_id in postorder(document) {
        let node = document.node(node_id);
        let instance = built.entry::<Value>(node_id as isize)?;
        if instance.is_nil() {
            continue;
        }
        wire_child_links(built, node, instance, root)?;
    }
    Ok(root)
}

fn collect_field_model_ids(value: &HydratedValue) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            HydratedValue::Model(id) => out.push(*id),
            HydratedValue::Array(items) => stack.extend(items.iter().rev()),
            _ => {}
        }
    }
    out
}

// ---- Emission: real Ruby model instances -> wire values -------------------

fn parse_float_or_fail(ruby: &Ruby, number: f64, json: bool) -> Result<String, Error> {
    if number.is_finite() {
        return Ok(lutaml_rs::values::float_wire(number));
    }
    let label = if number.is_nan() {
        "NaN"
    } else if number.is_sign_negative() {
        "-Infinity"
    } else {
        "Infinity"
    };
    if json {
        Err(json_generator_error(
            ruby,
            format!("{label} not allowed in JSON"),
        ))
    } else {
        Err(argument(
            ruby,
            format!("non-finite Float {label} cannot be represented as a wire value"),
        ))
    }
}

fn ruby_string_lossy_for_wire(ruby: &Ruby, value: Value, json: bool) -> Result<String, Error> {
    let Some(text) = RString::from_value(value) else {
        return Err(argument(ruby, "expected a Ruby String"));
    };
    match text.to_string() {
        Ok(text) => Ok(text),
        Err(_) if json => Err(json_generator_error(
            ruby,
            "source sequence is illegal/malformed utf-8",
        )),
        Err(_) => Err(argument(ruby, "Ruby String value is not valid UTF-8")),
    }
}

fn ruby_inspect(ruby: &Ruby, value: Value) -> String {
    let _ = ruby;
    value
        .funcall::<_, _, String>("inspect", ())
        .unwrap_or_else(|_| "<value>".to_owned())
}

fn unroll_type_wrapper(
    ruby: &Ruby,
    value: Value,
    type_value: Option<Value>,
) -> Result<Value, Error> {
    let Some(type_class) = type_value else {
        return Ok(value);
    };
    if !RClass::try_convert(type_class).is_ok() {
        return Ok(value);
    }
    let instance_of = value
        .funcall::<_, _, bool>("instance_of?", (type_class,))
        .unwrap_or(false);
    if instance_of {
        return value.funcall("value", ());
    }
    let _ = ruby;
    Ok(value)
}

fn hash_type_class(ruby: &Ruby) -> Option<Value> {
    nested_constant(ruby, &["Lutaml", "Model", "Type", "Hash"])
}

fn has_custom_hash_serialize(ruby: &Ruby, type_value: Value) -> Result<bool, Error> {
    let Some(hash_type) = hash_type_class(ruby) else {
        return Ok(false);
    };
    if RClass::try_convert(type_value).is_err() {
        return Ok(false);
    }
    let is_hash_type = type_value
        .funcall::<_, _, bool>("<=", (hash_type,))
        .unwrap_or(false);
    if !is_hash_type {
        return Ok(false);
    }
    let method_value: Value = type_value.funcall("method", (ruby.to_symbol("serialize"),))?;
    let owner: Value = method_value.funcall("owner", ())?;
    Ok(!owner.equal(hash_type)?)
}

fn serialize_scalar_item(
    ruby: &Ruby,
    type_value: Option<Value>,
    value: Value,
    json: bool,
) -> Result<HydratedValue, Error> {
    let value = unroll_type_wrapper(ruby, value, type_value)?;
    if value.is_nil() {
        return Ok(HydratedValue::Null);
    }
    if value.is_kind_of(ruby.class_true_class()) {
        return Ok(HydratedValue::Scalar(ScalarValue::Boolean(true)));
    }
    if value.is_kind_of(ruby.class_false_class()) {
        return Ok(HydratedValue::Scalar(ScalarValue::Boolean(false)));
    }
    let is_hash = RHash::from_value(value).is_some();
    let mut value = value;
    if is_hash {
        if let Some(type_class) = type_value {
            if has_custom_hash_serialize(ruby, type_class)? {
                value = type_class.funcall("serialize", (value,))?;
            }
        }
    } else if let Some(type_class) = type_value {
        if RClass::try_convert(type_class).is_ok() {
            value = type_class.funcall("serialize", (value,))?;
        }
    }
    if value.is_nil() {
        return Ok(HydratedValue::Null);
    }
    if value.is_kind_of(ruby.class_true_class()) {
        return Ok(HydratedValue::Scalar(ScalarValue::Boolean(true)));
    }
    if value.is_kind_of(ruby.class_false_class()) {
        return Ok(HydratedValue::Scalar(ScalarValue::Boolean(false)));
    }
    if RHash::from_value(value).is_some() {
        let neutral = ruby_wire_to_neutral(ruby, value, json)?;
        return Ok(HydratedValue::Raw(neutral));
    }
    if let Some(float) = Float::from_value(value) {
        let spelling = parse_float_or_fail(ruby, float.to_f64(), json)?;
        return Ok(HydratedValue::Scalar(ScalarValue::Text {
            builtin: BuiltinType::Float,
            value: spelling,
        }));
    }
    if Integer::from_value(value).is_some() {
        let text: String = value.funcall("to_s", ())?;
        return Ok(HydratedValue::Scalar(ScalarValue::Text {
            builtin: BuiltinType::Integer,
            value: text,
        }));
    }
    if let Some(symbol) = Symbol::from_value(value) {
        let text = symbol
            .name()
            .map(|name| name.into_owned())
            .map_err(|_| argument(ruby, "Symbol name is not valid UTF-8"))?;
        return Ok(HydratedValue::Scalar(ScalarValue::Text {
            builtin: BuiltinType::Symbol,
            value: text,
        }));
    }
    if RString::from_value(value).is_some() {
        let text = ruby_string_lossy_for_wire(ruby, value, json)?;
        return Ok(HydratedValue::Scalar(ScalarValue::Text {
            builtin: BuiltinType::String,
            value: text,
        }));
    }
    Err(argument(
        ruby,
        format!(
            "unsupported Ruby scalar value for emission: {}",
            ruby_inspect(ruby, value)
        ),
    ))
}

fn anchor_items(ruby: &Ruby, anchors: RArray, value: Value) -> Result<Option<Vec<usize>>, Error> {
    let array = if let Some(array) = RArray::from_value(value) {
        Some(array)
    } else if let Some(result) = value.check_funcall::<_, _, RArray>("to_a", ()) {
        Some(result?)
    } else {
        None
    };
    let Some(array) = array else {
        return Ok(None);
    };
    let _ = ruby;
    let len = array.len();
    let mut ids = Vec::with_capacity(len);
    for index in 0..len {
        let item: Value = array.entry(index as isize)?;
        let anchor = anchors.len();
        anchors.push(item)?;
        ids.push(anchor);
    }
    Ok(Some(ids))
}

fn anchor_value(anchors: RArray, value: Value) -> Result<usize, Error> {
    let anchor = anchors.len();
    anchors.push(value)?;
    Ok(anchor)
}

fn collection_is_empty(ruby: &Ruby, value: Value) -> Result<Option<bool>, Error> {
    let _ = ruby;
    if let Some(array) = RArray::from_value(value) {
        return Ok(Some(array.is_empty()));
    }
    if let Some(result) = value.check_funcall::<_, _, RArray>("to_a", ()) {
        let array = result?;
        return Ok(Some(array.is_empty()));
    }
    Ok(None)
}

fn using_default(ruby: &Ruby, instance: Value, attribute: &str) -> Result<bool, Error> {
    match instance.check_funcall::<_, _, bool>("using_default?", (ruby.to_symbol(attribute),)) {
        Some(result) => result,
        None => Ok(false),
    }
}

fn should_render_attribute(
    ruby: &Ruby,
    instance: Value,
    attribute: &str,
    value: Option<Value>,
    collection: bool,
) -> Result<bool, Error> {
    if !using_default(ruby, instance, attribute)? {
        return Ok(true);
    }
    if collection {
        if let Some(value) = value {
            if let Some(empty) = collection_is_empty(ruby, value)? {
                return Ok(!empty);
            }
        }
    }
    Ok(false)
}

fn instance_register(
    ruby: &Ruby,
    instance: Value,
    class_value: Value,
    plan_register: Option<&str>,
) -> Result<Value, Error> {
    let own = match instance.check_funcall::<_, _, Value>("lutaml_register", ()) {
        Some(result) => result?,
        None => ruby.qnil().as_value(),
    };
    if !own.is_nil() {
        return Ok(own);
    }
    let raw = register_value(ruby, plan_register);
    resolve_register(ruby, class_value, raw)
}

enum BuildTask {
    Enter {
        plan_id: String,
        anchor: usize,
        node_id: usize,
    },
    Exit {
        identity: u64,
    },
}

struct ModelBuilder<'r> {
    ruby: &'r Ruby,
    graph: &'r PlanGraph,
    json: bool,
    nodes: Vec<Option<HydratedModel>>,
    path: HashSet<u64>,
}

impl<'r> ModelBuilder<'r> {
    fn alloc_node(&mut self) -> usize {
        let id = self.nodes.len();
        self.nodes.push(None);
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn build_fields(
        &mut self,
        anchors: RArray,
        plan_id: &str,
        plan: &lutaml_rs::plan::Plan,
        rows: &[KvRow],
        instance: Value,
        node_id: usize,
        scheduled: &mut Vec<BuildTask>,
    ) -> Result<(), Error> {
        let ruby = self.ruby;
        let class_value = instance.class().as_value();
        let register = instance_register(ruby, instance, class_value, plan.register.as_deref())?;
        let mut fields: Vec<(String, FieldValue)> = Vec::new();
        let mut present: BTreeSet<String> = BTreeSet::new();

        for row in rows {
            match row {
                KvRow::Unmapped { .. } => {}
                KvRow::Scalar {
                    attribute,
                    collection,
                    ..
                } => {
                    let value = read_attribute(ruby, instance, attribute);
                    let render = should_render_attribute(
                        ruby,
                        instance,
                        attribute,
                        value.as_ref().copied(),
                        *collection,
                    )?;
                    let field = if !render {
                        FieldValue::Absent
                    } else {
                        match value {
                            None => FieldValue::Null,
                            Some(value) if value.is_nil() => FieldValue::Null,
                            Some(value) => {
                                let type_value =
                                    attribute_type(ruby, class_value, register, attribute)?;
                                if *collection {
                                    let item_anchors = match anchor_items(ruby, anchors, value)? {
                                        Some(ids) => ids,
                                        None => vec![anchor_value(anchors, value)?],
                                    };
                                    let mut hydrated = Vec::with_capacity(item_anchors.len());
                                    for anchor in item_anchors {
                                        let item: Value = anchors.entry(anchor as isize)?;
                                        hydrated.push(serialize_scalar_item(
                                            ruby, type_value, item, self.json,
                                        )?);
                                    }
                                    FieldValue::Value(HydratedValue::Array(hydrated))
                                } else {
                                    FieldValue::Value(serialize_scalar_item(
                                        ruby, type_value, value, self.json,
                                    )?)
                                }
                            }
                        }
                    };
                    if render {
                        present.insert(attribute.clone());
                    }
                    fields.push((attribute.clone(), field));
                }
                KvRow::Model {
                    attribute,
                    plan: child_plan,
                    polymorphic_map,
                    collection,
                    ..
                } => {
                    let value = read_attribute(ruby, instance, attribute);
                    let render = should_render_attribute(
                        ruby,
                        instance,
                        attribute,
                        value.as_ref().copied(),
                        *collection,
                    )?;
                    let field = if !render {
                        FieldValue::Absent
                    } else {
                        match value {
                            None => FieldValue::Null,
                            Some(value) if value.is_nil() => FieldValue::Null,
                            Some(value) => {
                                if *collection {
                                    let item_anchors = match anchor_items(ruby, anchors, value)? {
                                        Some(ids) => ids,
                                        None => vec![anchor_value(anchors, value)?],
                                    };
                                    let mut hydrated = Vec::with_capacity(item_anchors.len());
                                    for anchor in item_anchors {
                                        let item: Value = anchors.entry(anchor as isize)?;
                                        if item.is_nil() {
                                            hydrated.push(HydratedValue::Null);
                                            continue;
                                        }
                                        let resolved = resolve_polymorphic_plan(
                                            self.graph,
                                            child_plan,
                                            polymorphic_map.as_ref(),
                                            ruby,
                                            item,
                                        )?;
                                        let child_id = self.alloc_node();
                                        scheduled.push(BuildTask::Enter {
                                            plan_id: resolved,
                                            anchor,
                                            node_id: child_id,
                                        });
                                        hydrated.push(HydratedValue::Model(child_id));
                                    }
                                    FieldValue::Value(HydratedValue::Array(hydrated))
                                } else {
                                    let resolved = resolve_polymorphic_plan(
                                        self.graph,
                                        child_plan,
                                        polymorphic_map.as_ref(),
                                        ruby,
                                        value,
                                    )?;
                                    let anchor = anchor_value(anchors, value)?;
                                    let child_id = self.alloc_node();
                                    scheduled.push(BuildTask::Enter {
                                        plan_id: resolved,
                                        anchor,
                                        node_id: child_id,
                                    });
                                    FieldValue::Value(HydratedValue::Model(child_id))
                                }
                            }
                        }
                    };
                    if render {
                        present.insert(attribute.clone());
                    }
                    fields.push((attribute.clone(), field));
                }
                KvRow::ChildMap {
                    attribute,
                    plan: row_plan,
                    attr_type,
                    collection,
                    ..
                } => {
                    let value = read_attribute(ruby, instance, attribute);
                    let render = should_render_attribute(
                        ruby,
                        instance,
                        attribute,
                        value.as_ref().copied(),
                        *collection,
                    )?;
                    let field = if !render {
                        FieldValue::Absent
                    } else {
                        match value {
                            None => FieldValue::Null,
                            Some(value) if value.is_nil() => FieldValue::Null,
                            Some(value) => {
                                let child_plan_id = resolve_child_map_plan_id(
                                    self.graph,
                                    row_plan.as_deref(),
                                    attr_type,
                                    plan_id,
                                )
                                .ok_or_else(|| {
                                    argument(
                                        ruby,
                                        format!(
                                            "child_map row {attribute:?} in plan {plan_id:?} has no nested plan"
                                        ),
                                    )
                                })?;
                                let item_anchors = match anchor_items(ruby, anchors, value)? {
                                    Some(ids) => ids,
                                    None => vec![anchor_value(anchors, value)?],
                                };
                                let mut hydrated = Vec::with_capacity(item_anchors.len());
                                for anchor in item_anchors {
                                    let item: Value = anchors.entry(anchor as isize)?;
                                    if item.is_nil() {
                                        hydrated.push(HydratedValue::Null);
                                        continue;
                                    }
                                    let child_id = self.alloc_node();
                                    scheduled.push(BuildTask::Enter {
                                        plan_id: child_plan_id.clone(),
                                        anchor,
                                        node_id: child_id,
                                    });
                                    hydrated.push(HydratedValue::Model(child_id));
                                }
                                FieldValue::Value(HydratedValue::Array(hydrated))
                            }
                        }
                    };
                    if render {
                        present.insert(attribute.clone());
                    }
                    fields.push((attribute.clone(), field));
                }
            }
        }

        if let Some(unmapped) = plan.unmapped_row() {
            if let Some(value) = read_attribute(ruby, instance, &unmapped.target) {
                if !value.is_nil() {
                    let neutral = ruby_wire_to_neutral(ruby, value, self.json)?;
                    if let Neutral::Object(_) = neutral {
                        fields.push((
                            unmapped.target.clone(),
                            FieldValue::Value(HydratedValue::Raw(neutral)),
                        ));
                    }
                }
            }
        }

        self.nodes[node_id] = Some(HydratedModel {
            plan_id: plan_id.to_owned(),
            model: plan.model.clone(),
            fields,
            present_attributes: present,
            content_order: Vec::new(),
        });
        Ok(())
    }
}

fn read_attribute(ruby: &Ruby, instance: Value, attribute: &str) -> Option<Value> {
    match instance.check_funcall::<_, _, Value>(attribute, ()) {
        Some(Ok(value)) => Some(value),
        Some(Err(_)) => Some(ruby.qnil().as_value()),
        None => None,
    }
}

fn resolve_polymorphic_plan(
    graph: &PlanGraph,
    declared: &str,
    polymorphic: Option<&lutaml_rs::plan::PolymorphicMap>,
    ruby: &Ruby,
    instance: Value,
) -> Result<String, Error> {
    if let Some(poly) = polymorphic {
        let class_name = class_value_name(ruby, instance.class().as_value())?;
        if let Some(name) = class_name {
            for candidate in poly.cases.values() {
                if let Some(plan) = graph.plan(candidate) {
                    if plan.model == name {
                        return Ok(candidate.clone());
                    }
                }
            }
            if let Some(fallthrough) = &poly.fallthrough {
                if let Some(plan) = graph.plan(fallthrough) {
                    if plan.model == name {
                        return Ok(fallthrough.clone());
                    }
                }
            }
            if let Some(plan) = graph.plan(declared) {
                if plan.model == name {
                    return Ok(declared.to_owned());
                }
            }
        }
    }
    Ok(declared.to_owned())
}

fn class_value_name(ruby: &Ruby, class_value: Value) -> Result<Option<String>, Error> {
    let name: Value = class_value.funcall("name", ())?;
    if name.is_nil() {
        return Ok(None);
    }
    let text = ruby_string(ruby, name, "class name")?;
    Ok(Some(text))
}

fn resolve_child_map_plan_id(
    graph: &PlanGraph,
    row_plan: Option<&str>,
    attr_type: &str,
    owner: &str,
) -> Option<String> {
    if let Some(plan_id) = row_plan {
        if graph.plan(plan_id).is_some() {
            return Some(plan_id.to_owned());
        }
    }
    if !attr_type.is_empty() && graph.plan(attr_type).is_some() {
        return Some(attr_type.to_owned());
    }
    let _ = owner;
    None
}

/// Lower a real Ruby model instance through the plan emission pipeline and
/// return the wire neutral value.
///
/// Graph traversal uses an explicit heap stack: every Ruby instance read
/// during traversal is anchored in a Ruby-owned array and referenced through
/// anchor indices, so deep model chains emit without recursion and stay safe
/// under `GC.stress` and `GC.compact`.
pub(crate) fn emit_model(
    ruby: &Ruby,
    entry: &PlanEntry,
    instance: Value,
    format: PlanFormat,
) -> Result<Neutral, Error> {
    let json = matches!(format, PlanFormat::Json);
    let anchors = ruby.ary_new();
    anchors.push(instance)?;
    let mut builder = ModelBuilder {
        ruby,
        graph: &entry.graph,
        json,
        nodes: Vec::new(),
        path: HashSet::new(),
    };
    let root_id = builder.alloc_node();
    let mut tasks = vec![BuildTask::Enter {
        plan_id: entry.root_plan_id.clone(),
        anchor: 0,
        node_id: root_id,
    }];
    while let Some(task) = tasks.pop() {
        match task {
            BuildTask::Enter {
                plan_id,
                anchor,
                node_id,
            } => {
                let instance: Value = anchors.entry(anchor as isize)?;
                let identity = object_identity(ruby, instance)?;
                if builder.path.contains(&identity) {
                    return Err(cyclic_error(ruby, &class_name_of(ruby, instance)));
                }
                let Some(plan) = builder.graph.plan(&plan_id) else {
                    return Err(argument(
                        ruby,
                        format!("plan {plan_id:?} is not present in the plan graph"),
                    ));
                };
                let Some(rows) = plan.kv_rows() else {
                    return Err(argument(ruby, "plan has no key-value rows"));
                };
                builder.path.insert(identity);
                let mut scheduled = Vec::new();
                if let Err(error) = builder.build_fields(
                    anchors,
                    &plan_id,
                    plan,
                    rows,
                    instance,
                    node_id,
                    &mut scheduled,
                ) {
                    builder.path.remove(&identity);
                    return Err(error);
                }
                tasks.push(BuildTask::Exit { identity });
                for child in scheduled.into_iter().rev() {
                    tasks.push(child);
                }
            }
            BuildTask::Exit { identity } => {
                builder.path.remove(&identity);
            }
        }
    }
    let nodes = builder
        .nodes
        .into_iter()
        .enumerate()
        .map(|(index, node)| {
            node.ok_or_else(|| argument(ruby, format!("model node {index} was not built")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let document = HydratedDocument {
        root: root_id,
        nodes,
        namespace_prefixes: Default::default(),
    };
    let executor = Executor::new();
    crate::run_pure(|| executor.emit(&entry.graph, &entry.root_plan_id, &document))
        .map_err(|error| crate::plan_api::execution_error(ruby, &error))
}
