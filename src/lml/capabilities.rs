//! Capability probe and named refusal clauses for LML tooling parity.
//!
//! The probe reports what this build exposes without inspecting the
//! environment: grammar-dependent capabilities reflect the compile-time
//! `grammar` Cargo feature, and binding/CLI gaps are named explicitly rather
//! than implied. The refusal list is the single code-side list of constructs
//! this crate declines to approximate; `docs/parity/lml-tooling.adoc` mirrors
//! both lists and is kept in sync by `tests/lml_tooling.rs`.

use serde::{Deserialize, Serialize};

/// Refusal codes shared with the schema generator.
pub use super::schema::{REFUSAL_DEFAULT_VALUE, REFUSAL_ENUM_FROM_TABLE};

pub const REFUSAL_SCHEMA_UNSUPPORTED_OPTION: &str = "schema/unsupported_option";
pub const REFUSAL_SCHEMA_XSD: &str = "schema/unsupported_xsd";
pub const REFUSAL_SCHEMA_RELAXNG: &str = "schema/unsupported_relaxng";
pub const REFUSAL_SCHEMA_MODEL_CLASSES: &str = "schema/unsupported_model_classes";
pub const REFUSAL_LIVE_UNSUPPORTED_SHAPE: &str = "live/unsupported_shape";
pub const REFUSAL_LIVE_TRANSFER_SPANS: &str = "live/transfer_spans_unpositioned";
pub const REFUSAL_CLI_LUTAML_LML_COMMANDS: &str = "cli/lutaml_lml_commands";
pub const REFUSAL_BINDING_RUBY: &str = "binding/ruby_lml_tooling";
pub const REFUSAL_BINDING_PYTHON: &str = "binding/python_lml_tooling";

/// One capability reported by [`tooling_capabilities`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolingCapability {
    /// Stable capability identifier.
    pub id: String,
    /// Whether this build provides the capability.
    pub available: bool,
    /// Human-readable detail, including gaps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One named refusal clause reported by [`tooling_refusals`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolingRefusal {
    /// Stable refusal code.
    pub id: String,
    /// Area the refusal belongs to (`schema`, `live`, `cli`, or `binding`).
    pub scope: String,
    /// What is refused and why.
    pub detail: String,
}

/// Probe the LML tooling capabilities of this build.
///
/// Availability is a compile-time fact of the enabled Cargo features; no
/// environment variable or runtime filesystem probe changes the result.
pub fn tooling_capabilities() -> Vec<ToolingCapability> {
    let grammar = cfg!(feature = "grammar");
    let detail = |text: &str| Some(text.to_string());
    vec![
        ToolingCapability {
            id: "lml.document_graph".into(),
            available: true,
            detail: detail("Native LML document graph with JSON/YAML/XML transfers."),
        },
        ToolingCapability {
            id: "lml.parse".into(),
            available: true,
            detail: detail("Hand-written `.lml` recursive-descent parser over the declarative surface."),
        },
        ToolingCapability {
            id: "lml.canonical_formatter".into(),
            available: true,
            detail: detail("Canonical LML text form with byte-identical round trips."),
        },
        ToolingCapability {
            id: "lml.include_resolution".into(),
            available: true,
            detail: detail(
                "Single-document `include`/`require` resolution with relative paths, cycle detection, and flat-namespace collision diagnostics.",
            ),
        },
        ToolingCapability {
            id: "lml.include_manifest_sha256".into(),
            available: true,
            detail: detail("Deterministic per-file SHA-256 manifest in `LmlRuntime::include_manifest`."),
        },
        ToolingCapability {
            id: "lml.schema.json".into(),
            available: true,
            detail: detail("JSON Schema generation for the declarative LML subset."),
        },
        ToolingCapability {
            id: "lml.schema.yaml".into(),
            available: true,
            detail: detail("YAML Schema generation for the declarative LML subset."),
        },
        ToolingCapability {
            id: "lml.live_models".into(),
            available: true,
            detail: detail("Incremental live instance models with source-offset span tracking."),
        },
        ToolingCapability {
            id: "lml.source_spans".into(),
            available: true,
            detail: detail("Byte offsets and line/column spans on positioned `.lml` and XML-transfer nodes."),
        },
        ToolingCapability {
            id: "lml.parser_diagnostics".into(),
            available: grammar,
            detail: detail(
                "Sealed PARG parser boundary with the structured Diagnostic catalog (requires the `grammar` feature).",
            ),
        },
        ToolingCapability {
            id: "lml.grammar_lens".into(),
            available: grammar,
            detail: detail("Grammar lenses and constrained generation artifacts (requires the `grammar` feature)."),
        },
        ToolingCapability {
            id: "lml.cli.bundle_generate_check".into(),
            available: true,
            detail: detail("`lutaml-rs` binary generates and checks portable bundle artifacts."),
        },
        ToolingCapability {
            id: "lml.cli.lutaml_lml_commands".into(),
            available: false,
            detail: detail("Ruby `lutaml-lml` export/verify/import/generate-ruby commands are not implemented in the Rust binary."),
        },
        ToolingCapability {
            id: "binding.ruby.lml_tooling".into(),
            available: false,
            detail: detail("The Ruby binding (`lutaml/lutaml`) is not extended with the new include-manifest or schema-generation APIs."),
        },
        ToolingCapability {
            id: "binding.python.lml_tooling".into(),
            available: false,
            detail: detail("The Python binding (`lutaml/lutaml-py`) is not extended with the new include-manifest or schema-generation APIs."),
        },
    ]
}

/// The named refusal clauses documented in `docs/parity/lml-tooling.adoc`.
pub fn tooling_refusals() -> Vec<ToolingRefusal> {
    let entry = |id: &str, scope: &str, detail: &str| ToolingRefusal {
        id: id.to_string(),
        scope: scope.to_string(),
        detail: detail.to_string(),
    };
    vec![
        entry(
            REFUSAL_ENUM_FROM_TABLE,
            "schema",
            "Schema generation refuses an enum declared with `from_table` because expanding the table requires an artifact file that native schema generation does not load.",
        ),
        entry(
            REFUSAL_DEFAULT_VALUE,
            "schema",
            "Schema generation refuses a declared default literal that cannot be cast to the attribute's primitive JSON type.",
        ),
        entry(
            REFUSAL_SCHEMA_UNSUPPORTED_OPTION,
            "schema",
            "Schema options outside `id`, `title`, `description`, and `pretty` are not accepted; `title` is accepted and ignored like the Ruby generator.",
        ),
        entry(
            REFUSAL_SCHEMA_XSD,
            "schema",
            "XSD generation, import, and schema compilation are not implemented in the Rust crate.",
        ),
        entry(
            REFUSAL_SCHEMA_RELAXNG,
            "schema",
            "RELAX NG (RNG/RNC) generation and compilation are not implemented in the Rust crate.",
        ),
        entry(
            REFUSAL_SCHEMA_MODEL_CLASSES,
            "schema",
            "Generating model classes back from a schema (Ruby `generate_model_classes`) is not implemented.",
        ),
        entry(
            REFUSAL_LIVE_UNSUPPORTED_SHAPE,
            "live",
            "Live model edits outside instance attribute values and nested instances are refused with `live/unsupported_shape`.",
        ),
        entry(
            REFUSAL_LIVE_TRANSFER_SPANS,
            "live",
            "JSON and YAML transfer adapters decode through serde and carry no source positions; spans cover `.lml` and XML-transfer documents.",
        ),
        entry(
            REFUSAL_CLI_LUTAML_LML_COMMANDS,
            "cli",
            "The Rust CLI exposes bundle `generate`/`check` only; the Ruby `lutaml-lml` export, verify, import, and generate-ruby commands are absent.",
        ),
        entry(
            REFUSAL_BINDING_RUBY,
            "binding",
            "The Ruby binding (`lutaml/lutaml`) was not extended for this parity change; the include manifest and schema generation APIs are not exposed to Ruby bindings.",
        ),
        entry(
            REFUSAL_BINDING_PYTHON,
            "binding",
            "The Python binding (`lutaml/lutaml-py`) was not extended for this parity change; the include manifest and schema generation APIs are not exposed to Python bindings.",
        ),
    ]
}

/// Look up one capability by identifier.
pub fn capability(id: &str) -> Option<ToolingCapability> {
    tooling_capabilities()
        .into_iter()
        .find(|capability| capability.id == id)
}

/// Look up one refusal clause by identifier.
pub fn refusal(id: &str) -> Option<ToolingRefusal> {
    tooling_refusals()
        .into_iter()
        .find(|refusal| refusal.id == id)
}
