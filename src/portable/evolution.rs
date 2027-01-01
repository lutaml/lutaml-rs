//! Declarative wire-level model evolution (`evolution from:` steps).
//!
//! Each step operates on the source document's wire object, in declaration
//! order, over a deep copy of the caller's document. The evolved object is
//! then hydrated by the target model. Steps carried by Ruby as executable
//! blocks (`wire_merge with:`, `detect_version`) are not part of this module.

use super::failure;
use crate::contracts::{Bundle, ContractResult, ErrorReason, EvolutionStep};
use crate::portable::host::EvolutionBindings;
use crate::value::{ObjectMap, Value};
use std::collections::BTreeSet;

fn no_path(from: &str, target: &str) -> Box<crate::contracts::ContractError> {
    failure(
        ErrorReason::InvalidDocument,
        Some(target),
        None,
        "/evolution",
        format!("no evolution path from {from} to {target}"),
    )
}

/// The ordered steps from `from` to `target` in the declared evolution chain.
pub fn evolution_steps(
    bundle: &Bundle,
    target: &str,
    from: &str,
) -> ContractResult<Vec<EvolutionStep>> {
    if target == from {
        return Ok(Vec::new());
    }
    let mut path = vec![target.to_owned()];
    let mut seen = BTreeSet::new();
    seen.insert(target.to_owned());
    loop {
        let current = path.last().unwrap();
        let model = bundle.models.get(current).ok_or_else(|| {
            failure(
                ErrorReason::DanglingReference,
                Some(current),
                None,
                "/models",
                format!("unknown model {current}"),
            )
        })?;
        let Some(evolution) = &model.evolution else {
            return Err(no_path(from, target));
        };
        let next = evolution.from.clone();
        if !bundle.models.contains_key(&next) {
            return Err(failure(
                ErrorReason::DanglingReference,
                Some(current),
                None,
                "/evolution/from",
                format!("unknown evolution source {next}"),
            ));
        }
        if !seen.insert(next.clone()) {
            return Err(failure(
                ErrorReason::InvalidDocument,
                Some(target),
                None,
                "/evolution",
                "cyclic evolution chain",
            ));
        }
        path.push(next);
        if path.last().map(String::as_str) == Some(from) {
            break;
        }
    }
    let mut steps = Vec::new();
    for node in path[..path.len() - 1].iter().rev() {
        if let Some(evolution) = &bundle.models[node].evolution {
            steps.extend(evolution.steps.iter().cloned());
        }
    }
    Ok(steps)
}

/// Evolve a source wire object from `from` into `target`'s wire shape.
/// The caller's document is never mutated.
pub fn evolve_value(
    bundle: &Bundle,
    target: &str,
    from: &str,
    input: &Value,
) -> ContractResult<Value> {
    evolve_value_with_bindings(bundle, target, Some(from), input, &EvolutionBindings::new())
}

/// Resolve a `detect_version` callback answer to a model ID. Exact
/// `Model@register` identifiers win; otherwise the unique model whose class
/// name matches resolves.
fn detected_source(bundle: &Bundle, target: &str, name: &str) -> ContractResult<String> {
    if bundle.models.contains_key(name) {
        return Ok(name.to_owned());
    }
    let normalized = name.trim_start_matches("::");
    let matches: Vec<&str> = bundle
        .models
        .keys()
        .filter(|id| {
            let model = id.rsplit_once('@').map_or(id.as_str(), |(model, _)| model);
            model.trim_start_matches("::") == normalized
        })
        .map(String::as_str)
        .collect();
    match matches.as_slice() {
        [single] => Ok((*single).to_owned()),
        [] => Err(failure(
            ErrorReason::DanglingReference,
            Some(target),
            None,
            "/evolution",
            format!("detect_version returned unknown source model {name}"),
        )),
        _ => Err(failure(
            ErrorReason::InvalidDocument,
            Some(target),
            None,
            "/evolution",
            format!("detect_version source model {name} is ambiguous across registers"),
        )),
    }
}

/// Evolve a source wire object into `target`'s wire shape through the
/// declared evolution chain, using host callbacks for the executable steps:
/// `detect_version` resolves `from` when the caller does not name it, and
/// `wire_merge with:` steps call the bound merge. Without a bound callback the
/// step refuses with clause `model.evolution-executable`. The caller's
/// document is never mutated.
pub fn evolve_value_with_bindings(
    bundle: &Bundle,
    target: &str,
    from: Option<&str>,
    input: &Value,
    bindings: &EvolutionBindings,
) -> ContractResult<Value> {
    if !matches!(input, Value::Object(_)) {
        return Err(failure(
            ErrorReason::InvalidDocument,
            Some(target),
            None,
            "/input",
            "evolution source document must be an object",
        ));
    }
    let resolved_from;
    let from = match from {
        Some(from) => from,
        None => {
            if !bindings.has_detect_version() {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    Some(target),
                    None,
                    "/evolution",
                    crate::capability::clause_detail(
                        &crate::capability::MODEL_EVOLUTION_EXECUTABLE,
                        "detect_version is executable Ruby code; supply EvolutionBindings::detect_version",
                    ),
                ));
            }
            let detected = bindings.detect_version(input).ok_or_else(|| {
                failure(
                    ErrorReason::InvalidDocument,
                    Some(target),
                    None,
                    "/evolution",
                    "detect_version callback returned no source model",
                )
            })?;
            resolved_from = detected_source(bundle, target, &detected)?;
            &resolved_from
        }
    };
    let steps = evolution_steps(bundle, target, from)?;
    let mut document = input.clone();
    for step in &steps {
        apply_step(&mut document, step, target, bindings)?;
    }
    Ok(document)
}

fn insert_path(
    map: &mut ObjectMap,
    path: &[String],
    value: Value,
    target: &str,
) -> ContractResult<()> {
    let Some((first, rest)) = path.split_first() else {
        return Ok(());
    };
    if rest.is_empty() {
        map.insert(first.clone(), value);
        return Ok(());
    }
    if !map.contains_key(first) {
        map.insert(first.clone(), Value::Object(ObjectMap::new()));
    }
    let Some(next) = map.get_mut(first) else {
        unreachable!("the key was just inserted")
    };
    match next {
        Value::Object(nested) => insert_path(nested, rest, value, target),
        _ => Err(failure(
            ErrorReason::InvalidDocument,
            Some(target),
            None,
            "/evolution",
            format!("wire_move path segment {first:?} is not an object"),
        )),
    }
}

fn apply_step(
    document: &mut Value,
    step: &EvolutionStep,
    target: &str,
    bindings: &EvolutionBindings,
) -> ContractResult<()> {
    let Value::Object(map) = document else {
        return Err(failure(
            ErrorReason::InvalidDocument,
            Some(target),
            None,
            "/input",
            "evolution source document must be an object",
        ));
    };
    match step {
        EvolutionStep::WireRename { from, to } => {
            // The current name wins when both appear (Ruby keeps both keys).
            if !map.contains_key(to) {
                if let Some(value) = map.remove(from) {
                    map.insert(to.clone(), value);
                }
            }
        }
        EvolutionStep::WireMove { from, to } => {
            let Some(value) = map.remove(from) else {
                return Ok(());
            };
            if value.is_null() {
                return Ok(());
            }
            let segments = to.segments();
            if segments.is_empty() || segments.iter().any(String::is_empty) {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    Some(target),
                    None,
                    "/evolution",
                    "wire_move path segments must be non-empty",
                ));
            }
            insert_path(map, &segments, value, target)?;
        }
        EvolutionStep::WireMerge { from, to } => {
            let values: Vec<Value> = from
                .iter()
                .map(|key| map.remove(key).unwrap_or(Value::Null))
                .collect();
            if values.iter().all(|value| matches!(value, Value::Object(_))) {
                let mut merged = ObjectMap::new();
                for value in &values {
                    let Value::Object(entries) = value else {
                        unreachable!("checked object members")
                    };
                    for (key, item) in entries.entries() {
                        merged.insert(key.clone(), item.clone());
                    }
                }
                map.insert(to.clone(), Value::Object(merged));
            } else if let Some(merge) = bindings.wire_merge(target, to) {
                let value = merge(&values).map_err(|detail| {
                    failure(
                        ErrorReason::InvalidDocument,
                        Some(target),
                        None,
                        "/evolution",
                        format!("wire_merge with: callback failed: {detail}"),
                    )
                })?;
                map.insert(to.clone(), value);
            } else {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    Some(target),
                    None,
                    "/evolution",
                    crate::capability::clause_detail(
                        &crate::capability::MODEL_EVOLUTION_EXECUTABLE,
                        "wire_merge requires with: when the merged values are not all hashes; supply EvolutionBindings::wire_merge",
                    ),
                ));
            }
        }
        EvolutionStep::WireDrop { keys } => {
            for key in keys {
                map.remove(key);
            }
        }
    }
    Ok(())
}
