//! Python bindings for the LutaML Rust crate.
//!
//! The module mirrors the Ruby binding's compiled contract surface
//! (`validate_bundle`, `Record.parse` / `Record.serialize`) and exposes the
//! crate's portable-v2 loader, canonical writer, Rust generator surface, and
//! pure-LML executable runtime (compiled model classes with JSON/YAML/TOML/XML
//! codecs). New plan-engine entry points are added alongside existing names
//! without changing any existing name or signature.
// pyo3 0.22's create_exception! expands a `cfg(feature = "gil-refs")` check
// against the destination crate's feature set.
#![allow(unexpected_cfgs)]
// pyo3 0.22 macros trigger this lint on newer toolchains, and the compiled
// fixture modules emitted by build.rs carry two style lints.
#![allow(
    clippy::useless_conversion,
    clippy::vec_box,
    clippy::match_single_binding
)]
use lutaml_rs::ContractError;
use pyo3::create_exception;
#[cfg(feature = "portable")]
use pyo3::exceptions::PyTypeError;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
#[cfg(feature = "portable")]
use pyo3::types::PyBytes;
use pyo3::types::{PyDict, PyDictMethods};
#[cfg(feature = "portable")]
use std::collections::BTreeMap;

mod graph;

#[cfg(feature = "portable")]
use lutaml_rs::contracts::{
    Bundle, InputFormat, JsonCodecEmitter, ModelEmitter, TypeBinding, TypeBindings,
};
#[cfg(feature = "portable")]
use lutaml_rs::lml::{self, Node, Snapshot};

#[cfg(feature = "portable")]
mod lml_py;

#[cfg(feature = "grammar")]
mod grammar_py;

pub use lutaml_rs::{contracts, values};

include!(concat!(env!("OUT_DIR"), "/wiring.rs"));

create_exception!(
    _lutaml_native,
    LutamlError,
    PyValueError,
    "Raised when a portable contract, parse or validation check fails."
);

create_exception!(
    _lutaml_native,
    GraphError,
    LutamlError,
    "Raised when a graph operation fails; carries the kernel error code."
);

create_exception!(
    _lutaml_native,
    LmlParseError,
    LutamlError,
    "Raised when LML source text cannot be parsed or transferred."
);

create_exception!(
    _lutaml_native,
    LmlValidationError,
    LutamlError,
    "Raised when an LML model instance violates its compiled schema."
);

create_exception!(
    _lutaml_native,
    LmlCastError,
    LutamlError,
    "Raised when an LML model attribute cannot be cast to its declared type."
);

create_exception!(
    _lutaml_native,
    LmlIoError,
    LutamlError,
    "Raised when an LML file or directory cannot be read."
);

fn contract_error(error: &ContractError) -> PyErr {
    LutamlError::new_err(error.to_string())
}

/// Report the compiled bundle's identity as a dict with ``id``, ``version``
/// and ``checksum`` keys. It takes no runtime bundle input, matching the Ruby
/// binding's ``LutamlRs.validate_bundle``.
#[pyfunction]
fn validate_bundle(py: Python<'_>) -> PyResult<Py<PyAny>> {
    let identity = PyDict::new_bound(py);
    identity.set_item("id", BUNDLE_ID)?;
    identity.set_item("version", BUNDLE_VERSION)?;
    identity.set_item("checksum", BUNDLE_CHECKSUM)?;
    Ok(identity.into_any().unbind())
}

/// Run a declarative document-registry detection request (JSON) and return
/// the JSON response envelope. Mirrors
/// ``lutaml_rs::registry::wire::detect_json``.
#[pyfunction]
fn registry_detect_json(py: Python<'_>, request: String) -> String {
    py.allow_threads(|| lutaml_rs::registry::wire::detect_json(&request))
}

/// Describe the native surfaces compiled into this build.
#[pyfunction]
fn capabilities() -> Vec<&'static str> {
    #[cfg(any(feature = "portable", feature = "canon", feature = "grammar"))]
    let mut names = vec!["compiled-interop"];
    #[cfg(not(any(feature = "portable", feature = "canon", feature = "grammar")))]
    let names = vec!["compiled-interop"];
    #[cfg(feature = "portable")]
    names.extend([
        "portable-v2",
        "canonical-json",
        "rust-generator",
        "lml-runtime",
    ]);
    #[cfg(feature = "canon")]
    names.push("canonical-equivalence");
    #[cfg(feature = "grammar")]
    names.push("grammar");
    names
}

#[pyclass(name = "Record", module = "lutaml._lutaml_native")]
struct PyRecord(Record);

#[pymethods]
impl PyRecord {
    /// Parse a portable-exact-json-v1 record with the compiled model and
    /// validate it. Raises ``LutamlError`` (a ``ValueError``) on parse or
    /// validation failure.
    #[staticmethod]
    fn parse(py: Python<'_>, json: String) -> PyResult<Self> {
        let record = py
            .allow_threads(|| read_record(&json))
            .map_err(|error| contract_error(&error))?;
        py.allow_threads(|| record.validate()).map_err(|error| {
            LutamlError::new_err(format!(
                "{} at {}/{}",
                error.reason, error.model_id, error.attribute
            ))
        })?;
        Ok(Self(record))
    }

    /// Alias for ``parse``.
    #[staticmethod]
    fn from_json(py: Python<'_>, json: String) -> PyResult<Self> {
        Self::parse(py, json)
    }

    /// Serialize this record in portable-exact-json-v1 form.
    fn serialize(&self, py: Python<'_>) -> PyResult<String> {
        py.allow_threads(|| write_record(&self.0))
            .map_err(|error| contract_error(&error))
    }

    /// Alias for ``serialize``.
    fn to_json(&self, py: Python<'_>) -> PyResult<String> {
        self.serialize(py)
    }

    fn __repr__(&self) -> String {
        "<lutaml.Record>".to_owned()
    }
}

#[cfg(feature = "portable")]
fn source_bytes(source: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(bytes) = source.downcast::<PyBytes>() {
        Ok(bytes.as_bytes().to_vec())
    } else if let Ok(text) = source.extract::<String>() {
        Ok(text.into_bytes())
    } else {
        Err(PyTypeError::new_err("source must be str or bytes"))
    }
}

#[cfg(feature = "portable")]
fn input_format(format: Option<&str>) -> PyResult<InputFormat> {
    match format.map(str::to_ascii_lowercase).as_deref() {
        None | Some("json") => Ok(InputFormat::Json),
        Some("yaml" | "yml") => Ok(InputFormat::Yaml),
        Some(other) => Err(PyValueError::new_err(format!(
            "unsupported portable format {other:?}; expected \"json\" or \"yaml\""
        ))),
    }
}

#[cfg(feature = "portable")]
fn snapshot_id(snapshot: &Snapshot) -> Option<String> {
    let tree = snapshot.tree();
    if let Some(roots) = tree.get("roots").and_then(Node::array) {
        return roots.first().and_then(Node::string).map(str::to_owned);
    }
    tree.get("model").and_then(Node::string).map(|model| {
        match tree.get("register").and_then(Node::string) {
            Some(register) => format!("{model}@{register}"),
            None => model.to_owned(),
        }
    })
}

#[cfg(feature = "portable")]
fn snapshot_version(snapshot: &Snapshot) -> Option<u64> {
    let tree = snapshot.tree();
    tree.get("lml_bundle")
        .and_then(Node::integer)
        .or_else(|| tree.get("lml").and_then(Node::integer))
}

#[cfg(feature = "portable")]
fn snapshot_roots(snapshot: &Snapshot) -> Vec<String> {
    snapshot
        .tree()
        .get("roots")
        .and_then(Node::array)
        .map(|roots| {
            roots
                .iter()
                .filter_map(Node::string)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// A validated, immutable portable-v2 snapshot. The canonical JSON bytes and
/// checksum are pinned at load time, matching the Rust `lml::Snapshot`.
#[cfg(feature = "portable")]
#[pyclass(name = "PortableBundle", module = "lutaml._lutaml_native")]
#[derive(Clone)]
struct PortableBundle(Snapshot);

#[cfg(feature = "portable")]
#[pymethods]
impl PortableBundle {
    /// Load and validate a portable-v2 bundle (or a legacy v1 model document).
    /// ``source`` is a ``str`` or ``bytes``; ``format`` is ``"json"`` (default)
    /// or ``"yaml"`` / ``"yml"``.
    #[staticmethod]
    #[pyo3(signature = (source, format = None))]
    fn load(py: Python<'_>, source: &Bound<'_, PyAny>, format: Option<&str>) -> PyResult<Self> {
        let bytes = source_bytes(source)?;
        let format = input_format(format)?;
        let snapshot = py
            .allow_threads(|| lml::load(&bytes, format))
            .map_err(|error| contract_error(&error))?;
        Ok(Self(snapshot))
    }

    /// Load from JSON text or bytes.
    #[staticmethod]
    fn from_json(py: Python<'_>, source: &Bound<'_, PyAny>) -> PyResult<Self> {
        Self::load(py, source, Some("json"))
    }

    /// Load from YAML text or bytes.
    #[staticmethod]
    fn from_yaml(py: Python<'_>, source: &Bound<'_, PyAny>) -> PyResult<Self> {
        Self::load(py, source, Some("yaml"))
    }

    /// Canonical checksum (``sha256:...``) pinned by the loader.
    #[getter]
    fn checksum(&self) -> &str {
        self.0.checksum()
    }

    /// Canonical portable JSON text pinned by the loader.
    #[getter]
    fn canonical_json(&self) -> &str {
        self.0.canonical_json()
    }

    /// First declared root model ID, or the model ID of a single document.
    #[getter]
    fn id(&self) -> Option<String> {
        snapshot_id(&self.0)
    }

    /// Bundle/document format version (``lml_bundle`` or ``lml``).
    #[getter]
    fn version(&self) -> Option<u64> {
        snapshot_version(&self.0)
    }

    /// Declared root model IDs in declaration order (empty for a non-bundle).
    #[getter]
    fn roots(&self) -> Vec<String> {
        snapshot_roots(&self.0)
    }

    /// Raise when ``expected`` differs from ``checksum``.
    fn verify_checksum(&self, expected: &str) -> PyResult<()> {
        self.0
            .verify_checksum(expected)
            .map_err(|error| contract_error(&error))
    }

    /// Write the pinned canonical JSON text (same as ``canonical_json``).
    fn write(&self) -> String {
        self.0.canonical_json().to_owned()
    }

    /// Serialize the typed bundle graph as JSON (bundles only).
    fn bundle_json(&self) -> PyResult<String> {
        let bundle = self.0.bundle().map_err(|error| contract_error(&error))?;
        serde_json::to_string(&bundle).map_err(|error| LutamlError::new_err(error.to_string()))
    }

    fn __repr__(&self) -> String {
        match (snapshot_id(&self.0), snapshot_version(&self.0)) {
            (Some(id), Some(version)) => format!(
                "PortableBundle(id={id:?}, version={version}, checksum={:?})",
                self.0.checksum()
            ),
            _ => format!("PortableBundle(checksum={:?})", self.0.checksum()),
        }
    }
}

/// Validate a portable-v2 bundle or v1 model document and return its identity
/// as ``{"id", "version", "checksum"}``. Raises ``LutamlError`` on refusal.
#[cfg(feature = "portable")]
#[pyfunction]
#[pyo3(signature = (source, format = None))]
fn validate_portable(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    format: Option<&str>,
) -> PyResult<Py<PyAny>> {
    let bundle = PortableBundle::load(py, source, format)?;
    let identity = PyDict::new_bound(py);
    identity.set_item("id", snapshot_id(&bundle.0))?;
    identity.set_item("version", snapshot_version(&bundle.0))?;
    identity.set_item("checksum", bundle.0.checksum())?;
    Ok(identity.into_any().unbind())
}

/// Validate a portable-v2 document and write its canonical JSON text.
#[cfg(feature = "portable")]
#[pyfunction]
#[pyo3(signature = (source, format = None))]
fn write_portable(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    format: Option<&str>,
) -> PyResult<String> {
    Ok(PortableBundle::load(py, source, format)?
        .canonical_json()
        .to_owned())
}

#[cfg(feature = "portable")]
fn load_bundle(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    format: Option<&str>,
) -> PyResult<Bundle> {
    let bytes = source_bytes(source)?;
    let format = input_format(format)?;
    py.allow_threads(|| lml::load_bundle(&bytes, format))
        .map_err(|error| contract_error(&error))
}

#[cfg(feature = "portable")]
fn parse_bindings(bindings: Option<&Bound<'_, PyAny>>) -> PyResult<TypeBindings> {
    let mut result = TypeBindings::new();
    let Some(value) = bindings else {
        return Ok(result);
    };
    if value.is_none() {
        return Ok(result);
    }
    let dict = value
        .downcast::<PyDict>()
        .map_err(|_| PyTypeError::new_err("bindings must be a dict"))?;
    let types = match dict.get_item("types")? {
        Some(inner) if inner.is_instance_of::<PyDict>() => inner
            .downcast_into::<PyDict>()
            .map_err(|_| PyTypeError::new_err("bindings.types must be a dict"))?,
        _ => dict.clone(),
    };
    for (key, entry) in types.iter() {
        let id: String = key
            .extract()
            .map_err(|_| PyTypeError::new_err("binding keys must be strings"))?;
        let entry = entry
            .downcast::<PyDict>()
            .map_err(|_| PyTypeError::new_err(format!("binding {id}: expected a dict")))?;
        let rust_type = entry
            .get_item("rust_type")?
            .ok_or_else(|| PyValueError::new_err(format!("binding {id}: rust_type is required")))?
            .extract::<String>()
            .map_err(|_| {
                PyValueError::new_err(format!("binding {id}: rust_type must be a string"))
            })?;
        let codec = match entry.get_item("codec")? {
            Some(value) if !value.is_none() => Some(value.extract::<String>().map_err(|_| {
                PyValueError::new_err(format!("binding {id}: codec must be a string or None"))
            })?),
            _ => None,
        };
        result.insert(id, TypeBinding { rust_type, codec });
    }
    Ok(result)
}

#[cfg(feature = "portable")]
fn source_map_to_py(py: Python<'_>, files: BTreeMap<String, String>) -> PyResult<Py<PyAny>> {
    let dict = PyDict::new_bound(py);
    for (path, source) in files {
        dict.set_item(path, source)?;
    }
    Ok(dict.into_any().unbind())
}

/// Map each stable model ID to its generated Rust type name.
#[cfg(feature = "portable")]
#[pyfunction]
#[pyo3(signature = (source, format = None))]
fn model_names(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    format: Option<&str>,
) -> PyResult<Py<PyAny>> {
    let bundle = load_bundle(py, source, format)?;
    let names =
        lutaml_rs::generator::model_names(&bundle).map_err(|error| contract_error(&error))?;
    source_map_to_py(py, names)
}

/// Generate Rust model definitions (``models.rs``) from a portable-v2 bundle.
/// ``bindings`` is an optional dict keyed by value-type ID, or the CLI shape
/// ``{"types": {id: {"rust_type": ..., "codec": ...}}}``.
#[cfg(feature = "portable")]
#[pyfunction]
#[pyo3(signature = (source, format = None, bindings = None))]
fn generate_models(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    format: Option<&str>,
    bindings: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<PyAny>> {
    let bundle = load_bundle(py, source, format)?;
    let bindings = parse_bindings(bindings)?;
    let files = py
        .allow_threads(|| lutaml_rs::generator::RustEmitter.generate_models(&bundle, &bindings))
        .map_err(|error| contract_error(&error))?;
    source_map_to_py(py, files)
}

/// Generate Rust JSON codecs (``json_codecs.rs``) from a portable-v2 bundle.
#[cfg(feature = "portable")]
#[pyfunction]
#[pyo3(signature = (source, format = None, bindings = None))]
fn generate_json_codecs(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    format: Option<&str>,
    bindings: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<PyAny>> {
    let bundle = load_bundle(py, source, format)?;
    let bindings = parse_bindings(bindings)?;
    let files = py
        .allow_threads(|| {
            lutaml_rs::codecs::RustJsonEmitter.generate_json_codecs(&bundle, &bindings)
        })
        .map_err(|error| contract_error(&error))?;
    source_map_to_py(py, files)
}

#[cfg(feature = "canon")]
fn canon_error(error: lutaml_rs::canon::CanonError) -> PyErr {
    LutamlError::new_err(error.to_string())
}

/// Canonical form of an XML (C14N 1.1), JSON (RFC 8785 JCS), or YAML
/// document, matching ``lutaml_rs::canon::canonical_form``.
#[cfg(feature = "canon")]
#[pyfunction]
fn canonical_form(py: Python<'_>, format: String, input: String) -> PyResult<String> {
    py.allow_threads(|| {
        let format = lutaml_rs::canon::Format::from_name(&format)?;
        lutaml_rs::canon::canonical_form(format, &input)
    })
    .map_err(canon_error)
}

/// Lowercase SHA-256 digest of the canonical form for XML, JSON, or YAML.
#[cfg(feature = "canon")]
#[pyfunction]
fn canonical_digest(py: Python<'_>, format: String, input: String) -> PyResult<String> {
    py.allow_threads(|| {
        let format = lutaml_rs::canon::Format::from_name(&format)?;
        lutaml_rs::canon::canonical_digest(format, &input)
    })
    .map_err(canon_error)
}

/// Canonical equivalence for XML, JSON, or YAML under an optional named
/// profile (``default``, ``strict``, ``rendered``, ``spec_friendly``,
/// ``content_only``).
#[cfg(feature = "canon")]
#[pyfunction]
#[pyo3(signature = (format, first, second, profile = None))]
fn canonical_equivalent(
    py: Python<'_>,
    format: String,
    first: String,
    second: String,
    profile: Option<String>,
) -> PyResult<bool> {
    py.allow_threads(|| {
        let format = lutaml_rs::canon::Format::from_name(&format)?;
        match profile {
            Some(profile) => {
                let profile = lutaml_rs::canon::parse_profile(&profile)?;
                lutaml_rs::canon::equivalent_with_profile(format, &first, &second, profile)
            }
            None => lutaml_rs::canon::equivalent(format, &first, &second),
        }
    })
    .map_err(canon_error)
}

/// Structured canon diff as a JSON object
/// ``{format, profile, equivalent, differences: [...]}``.
#[cfg(feature = "canon")]
#[pyfunction]
#[pyo3(signature = (format, first, second, profile = None))]
fn canonical_diff(
    py: Python<'_>,
    format: String,
    first: String,
    second: String,
    profile: Option<String>,
) -> PyResult<String> {
    py.allow_threads(|| {
        let format = lutaml_rs::canon::Format::from_name(&format)?;
        let profile = profile
            .as_deref()
            .map(lutaml_rs::canon::parse_profile)
            .transpose()?;
        lutaml_rs::canon::diff_json(format, &first, &second, profile)
    })
    .map_err(canon_error)
}

#[pymodule]
fn _lutaml_native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("LutamlError", py.get_type_bound::<LutamlError>())?;
    m.add("GraphError", py.get_type_bound::<GraphError>())?;
    m.add("LmlParseError", py.get_type_bound::<LmlParseError>())?;
    m.add(
        "LmlValidationError",
        py.get_type_bound::<LmlValidationError>(),
    )?;
    m.add("LmlCastError", py.get_type_bound::<LmlCastError>())?;
    m.add("LmlIoError", py.get_type_bound::<LmlIoError>())?;
    m.add_function(wrap_pyfunction!(validate_bundle, m)?)?;
    m.add_function(wrap_pyfunction!(capabilities, m)?)?;
    m.add_function(wrap_pyfunction!(registry_detect_json, m)?)?;
    m.add_class::<PyRecord>()?;
    graph::register(m)?;
    #[cfg(feature = "portable")]
    {
        m.add_class::<PortableBundle>()?;
        m.add_function(wrap_pyfunction!(validate_portable, m)?)?;
        m.add_function(wrap_pyfunction!(write_portable, m)?)?;
        m.add_function(wrap_pyfunction!(model_names, m)?)?;
        m.add_function(wrap_pyfunction!(generate_models, m)?)?;
        m.add_function(wrap_pyfunction!(generate_json_codecs, m)?)?;
        m.add_class::<lml_py::PyLmlCompiled>()?;
        m.add_class::<lml_py::PyLmlCodec>()?;
        m.add_class::<lml_py::PyLmlInstance>()?;
        m.add_function(wrap_pyfunction!(lml_py::compile_lml, m)?)?;
        m.add_function(wrap_pyfunction!(lml_py::load_lml, m)?)?;
    }
    #[cfg(feature = "canon")]
    {
        m.add_function(wrap_pyfunction!(canonical_form, m)?)?;
        m.add_function(wrap_pyfunction!(canonical_digest, m)?)?;
        m.add_function(wrap_pyfunction!(canonical_equivalent, m)?)?;
        m.add_function(wrap_pyfunction!(canonical_diff, m)?)?;
    }
    #[cfg(feature = "grammar")]
    grammar_py::register(m)?;
    Ok(())
}
