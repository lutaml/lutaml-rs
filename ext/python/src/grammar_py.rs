//! Grammar-lens and grammar-constrained-generation bindings (optional
//! `grammar` feature): PARG artifact parsing, bound-value extraction, render
//! and the constrained-decoding descriptor/state/allowed-token surface.
//!
//! Mirrors the WASM `portable_grammar_*` and Ruby `GrammarLens` /
//! `ConstrainedDecoder` entry points: inputs are sealed PARG artifact JSON
//! envelopes (or `.parg` source paths are not accepted — JSON envelopes, as
//! in WASM), results are JSON text.

use std::collections::BTreeMap;
use std::sync::Arc;

use lutaml_rs::grammar::{ArtifactIdentity, ConstrainedDecoder, GrammarArtifact, GrammarLens};
use pyo3::prelude::*;

use crate::LutamlError;

fn grammar_error(context: &str, message: impl std::fmt::Display) -> PyErr {
    LutamlError::new_err(format!("{context}: {message}"))
}

fn load_artifact(artifact_json: &str) -> PyResult<GrammarArtifact> {
    GrammarArtifact::from_json(artifact_json)
        .map_err(|error| grammar_error("grammar artifact", error))
}

fn lens(artifact_json: &str, format: &str, entry: &str) -> PyResult<GrammarLens> {
    let artifact = load_artifact(artifact_json)?;
    Ok(GrammarLens::new(
        format,
        Arc::new(artifact),
        entry,
        BTreeMap::new(),
    ))
}

fn constrained_decoder(
    artifact_json: &str,
    entry: &str,
    expected_identity_json: Option<&str>,
) -> PyResult<ConstrainedDecoder> {
    let artifact = load_artifact(artifact_json)?;
    let expected = expected_identity_json
        .map(str::trim)
        .filter(|text| !text.is_empty());
    match expected {
        Some(expected_json) => {
            let expected: ArtifactIdentity = serde_json::from_str(expected_json)
                .map_err(|error| grammar_error("expected identity", error))?;
            ConstrainedDecoder::with_identity(artifact, entry, &expected)
        }
        None => ConstrainedDecoder::new(artifact, entry),
    }
    .map_err(|error| grammar_error("grammar constrained decoder", error))
}

fn vocabulary(vocabulary_json: &str) -> PyResult<Vec<String>> {
    serde_json::from_str(vocabulary_json).map_err(|error| grammar_error("vocabulary", error))
}

fn to_json<T: serde::Serialize>(value: &T) -> PyResult<String> {
    serde_json::to_string(value).map_err(|error| grammar_error("grammar output", error))
}

/// Parse a grammar-lens input with a sealed PARG artifact JSON envelope and
/// return the bound value map as JSON.
#[pyfunction]
fn grammar_values(
    py: Python<'_>,
    artifact_json: String,
    format: String,
    entry: String,
    input: String,
) -> PyResult<String> {
    py.allow_threads(|| {
        let lens = lens(&artifact_json, &format, &entry)?;
        let values = lens
            .values(&input)
            .map_err(|error| grammar_error("grammar lens", error))?;
        to_json(&values)
    })
}

/// Parse a grammar-lens input with explicit security bounds JSON overriding
/// the grammar's effective bounds.
#[pyfunction]
fn grammar_values_with_bounds(
    py: Python<'_>,
    artifact_json: String,
    format: String,
    entry: String,
    input: String,
    bounds_json: String,
) -> PyResult<String> {
    py.allow_threads(|| {
        let bounds: lutaml_rs::lml::LmlSecurityBounds = serde_json::from_str(&bounds_json)
            .map_err(|error| grammar_error("security bounds", error))?;
        let lens = lens(&artifact_json, &format, &entry)?.with_bounds(bounds);
        let values = lens
            .values(&input)
            .map_err(|error| grammar_error("grammar lens", error))?;
        to_json(&values)
    })
}

/// Render a named artifact render variant from a grammar-lens input.
#[pyfunction]
fn grammar_render(
    py: Python<'_>,
    artifact_json: String,
    format: String,
    entry: String,
    input: String,
    variant: String,
) -> PyResult<String> {
    py.allow_threads(|| {
        let lens = lens(&artifact_json, &format, &entry)?;
        lens.render_string(&input, &variant)
            .map_err(|error| grammar_error("grammar lens render", error))
    })
}

/// `sha256(JCS(bound value tree))` of a grammar-lens input.
#[pyfunction]
fn grammar_canonical_sha256(
    py: Python<'_>,
    artifact_json: String,
    format: String,
    entry: String,
    input: String,
) -> PyResult<String> {
    py.allow_threads(|| {
        let lens = lens(&artifact_json, &format, &entry)?;
        let values = lens
            .values(&input)
            .map_err(|error| grammar_error("grammar lens", error))?;
        lens.canonical_sha256(&values)
            .map_err(|error| grammar_error("grammar lens", error))
    })
}

/// The constrained-generation descriptor derived from a sealed PARG artifact
/// JSON envelope; `expected_identity_json` is an optional JSON identity pin
/// (`{"source_hash": ..., "semantics_hash": ..., "checksum": ...}`).
#[pyfunction]
#[pyo3(signature = (artifact_json, entry, expected_identity_json = None))]
fn grammar_constrained_descriptor(
    py: Python<'_>,
    artifact_json: String,
    entry: String,
    expected_identity_json: Option<String>,
) -> PyResult<String> {
    py.allow_threads(|| {
        let decoder =
            constrained_decoder(&artifact_json, &entry, expected_identity_json.as_deref())?;
        to_json(&decoder.descriptor().to_value())
    })
}

/// The constrained state (`complete`/`alive`/`dead`, allowed characters and
/// allowed terminals) of `prefix` under the artifact entry.
#[pyfunction]
fn grammar_constrained_state(
    py: Python<'_>,
    artifact_json: String,
    entry: String,
    prefix: String,
) -> PyResult<String> {
    py.allow_threads(|| {
        let decoder = constrained_decoder(&artifact_json, &entry, None)?;
        let state = decoder
            .state(&prefix)
            .map_err(|error| grammar_error("grammar constrained state", error))?;
        to_json(&state)
    })
}

/// The allowed token texts (JSON string array) from `vocabulary_json` at
/// `prefix`.
#[pyfunction]
fn grammar_constrained_allowed_tokens(
    py: Python<'_>,
    artifact_json: String,
    entry: String,
    prefix: String,
    vocabulary_json: String,
) -> PyResult<String> {
    py.allow_threads(|| {
        let decoder = constrained_decoder(&artifact_json, &entry, None)?;
        let vocabulary = vocabulary(&vocabulary_json)?;
        let allowed = decoder
            .allowed_tokens(&prefix, &vocabulary)
            .map_err(|error| grammar_error("grammar constrained tokens", error))?;
        to_json(&allowed)
    })
}

/// Deterministically generate from `prefix` with `vocabulary_json` (JSON
/// string array), stopping at the first complete parse or after `cap` tokens.
/// Returns the generated document JSON
/// (`{"text": ..., "tokens": [...], "complete": ...}`).
#[pyfunction]
fn grammar_constrained_generate(
    py: Python<'_>,
    artifact_json: String,
    entry: String,
    prefix: String,
    vocabulary_json: String,
    cap: u32,
) -> PyResult<String> {
    py.allow_threads(|| {
        let decoder = constrained_decoder(&artifact_json, &entry, None)?;
        let vocabulary = vocabulary(&vocabulary_json)?;
        let generated = decoder
            .generate_from(&prefix, &vocabulary, cap as usize)
            .map_err(|error| grammar_error("grammar constrained generate", error))?;
        to_json(&generated)
    })
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(grammar_values, m)?)?;
    m.add_function(wrap_pyfunction!(grammar_values_with_bounds, m)?)?;
    m.add_function(wrap_pyfunction!(grammar_render, m)?)?;
    m.add_function(wrap_pyfunction!(grammar_canonical_sha256, m)?)?;
    m.add_function(wrap_pyfunction!(grammar_constrained_descriptor, m)?)?;
    m.add_function(wrap_pyfunction!(grammar_constrained_state, m)?)?;
    m.add_function(wrap_pyfunction!(grammar_constrained_allowed_tokens, m)?)?;
    m.add_function(wrap_pyfunction!(grammar_constrained_generate, m)?)?;
    Ok(())
}
