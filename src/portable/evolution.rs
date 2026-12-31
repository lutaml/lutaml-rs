//! Declarative wire-level model evolution (`evolution from:` steps).
//!
//! Each step operates on the source document's wire object, in declaration
//! order, over a deep copy of the caller's document. The evolved object is
//! then hydrated by the target model. Steps carried by Ruby as executable
//! blocks (`wire_merge with:`, `detect_version`) are not part of this module.

use super::failure;
use crate::contracts::{Bundle, ContractResult, ErrorReason, EvolutionStep};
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
    if !matches!(input, Value::Object(_)) {
        return Err(failure(
            ErrorReason::InvalidDocument,
            Some(target),
            None,
            "/input",
            "evolution source document must be an object",
        ));
    }
    let steps = evolution_steps(bundle, target, from)?;
    let mut document = input.clone();
    for step in &steps {
        apply_step(&mut document, step, target)?;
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

fn apply_step(document: &mut Value, step: &EvolutionStep, target: &str) -> ContractResult<()> {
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
            let mut merged = ObjectMap::new();
            for key in from {
                let Some(Value::Object(entries)) = map.remove(key) else {
                    return Err(failure(
                        ErrorReason::InvalidDocument,
                        Some(target),
                        None,
                        "/evolution",
                        "wire_merge requires all merged values to be hashes (a with: block is Ruby host code)",
                    ));
                };
                for (key, item) in entries.entries() {
                    merged.insert(key.clone(), item.clone());
                }
            }
            map.insert(to.clone(), Value::Object(merged));
        }
        EvolutionStep::WireDrop { keys } => {
            for key in keys {
                map.remove(key);
            }
        }
    }
    Ok(())
}
