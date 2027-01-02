//! Ruby model/validation and serialization-format capability matrices with
//! stable named refusal clauses (lutaml/lutaml-rs#72, #73).
//!
//! The matrices are declarative data: every entry is either `supported` with
//! parity evidence, `partial` with the implemented scope recorded, or
//! `refused` with a stable clause id. Unsupported features refuse through a
//! shared clause marker (`refused clause <id>: <detail>`) so a caller can
//! recover the clause from a [`ContractError`] with
//! [`ContractError::refusal_clause`] instead of parsing free-form prose.
//!
//! `docs/parity/model-formats.adoc` renders the model/format/execution
//! matrices and `docs/parity/libraries.adoc` renders the library matrix for
//! reviewers; `docs/parity/host-bridge.adoc` renders the host-only feature
//! bridge matrix (`HOST_CAPABILITIES`, issue #228), and
//! `docs/parity/inventory.yaml` remains the separate reviewed inventory.

use crate::contracts::{ContractError, ErrorReason};
use crate::plan::PlanFormat;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// Prefix of the structured clause marker embedded in refusal details.
pub const CLAUSE_PREFIX: &str = "refused clause ";

/// Support status vocabulary of the capability matrices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityStatus {
    /// Implemented with parity evidence (declaration, plan, codec, or tests).
    Supported,
    /// A documented subset is implemented; the remaining scope is named.
    Partial,
    /// Not implemented; refused with the attached named clause.
    Refused,
    /// Intrinsically a Ruby host mechanism (executable Ruby code or live
    /// class/registry objects); refused with the attached named clause.
    #[serde(rename = "ruby-host-only")]
    RubyHostOnly,
}

impl CapabilityStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Partial => "partial",
            Self::Refused => "refused",
            Self::RubyHostOnly => "ruby-host-only",
        }
    }
}

impl fmt::Display for CapabilityStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Matrix area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityArea {
    Model,
    Format,
    Execution,
    /// Non-format library surfaces (path, store, vformat/vcard/vobject DSL
    /// boundaries and Liquid drops).
    Library,
    /// Host-only feature bridge rows and the versioned callback protocol
    /// (lutaml-rs#228).
    Host,
}

impl CapabilityArea {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Format => "format",
            Self::Execution => "execution",
            Self::Library => "library",
            Self::Host => "host",
        }
    }
}

impl fmt::Display for CapabilityArea {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A stable named refusal clause. `id` is the wire/join key; `message` is the
/// human-readable reason. Clauses are versioned by adding new ids, never by
/// renaming an existing one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RefusalClause {
    pub id: &'static str,
    pub message: &'static str,
}

impl RefusalClause {
    const fn new(id: &'static str, message: &'static str) -> Self {
        Self { id, message }
    }

    pub fn as_str(&self) -> &'static str {
        self.id
    }
}

impl fmt::Display for RefusalClause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id)
    }
}

impl Serialize for RefusalClause {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("RefusalClause", 2)?;
        state.serialize_field("id", self.id)?;
        state.serialize_field("message", self.message)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for RefusalClause {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Id(String),
            Object { id: String },
        }
        let id = match Wire::deserialize(deserializer)? {
            Wire::Id(id) => id,
            Wire::Object { id } => id,
        };
        clause_by_id(&id)
            .copied()
            .ok_or_else(|| serde::de::Error::custom(format!("unknown refusal clause {id:?}")))
    }
}

/// One row of a capability matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CapabilityEntry {
    pub id: &'static str,
    pub area: CapabilityArea,
    pub title: &'static str,
    pub status: CapabilityStatus,
    pub clause: Option<&'static RefusalClause>,
    pub evidence: &'static [&'static str],
    pub scope: &'static str,
    pub aliases: &'static [&'static str],
}

impl CapabilityEntry {
    pub fn refusal_clause(&self) -> Option<&'static RefusalClause> {
        self.clause
    }

    pub fn is_supported(&self) -> bool {
        self.status == CapabilityStatus::Supported
    }

    pub fn is_refused(&self) -> bool {
        self.status == CapabilityStatus::Refused
    }

    pub fn is_ruby_host_only(&self) -> bool {
        self.status == CapabilityStatus::RubyHostOnly
    }
}

/// A structured refusal pairing a feature name with its stable clause.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedRefusal {
    pub feature: String,
    pub clause: RefusalClause,
    pub detail: String,
}

impl NamedRefusal {
    pub fn new(
        feature: impl Into<String>,
        clause: &'static RefusalClause,
        detail: impl AsRef<str>,
    ) -> Self {
        Self {
            feature: feature.into(),
            clause: *clause,
            detail: detail.as_ref().to_owned(),
        }
    }

    pub fn clause_id(&self) -> &'static str {
        self.clause.id
    }

    /// The structured detail line: `refused clause <id>: <detail>`.
    pub fn line(&self) -> String {
        clause_detail(&self.clause, &self.detail)
    }

    /// Convert to the shared contract error shape for host integration.
    pub fn to_contract_error(&self, reason: ErrorReason) -> Box<ContractError> {
        Box::new(ContractError {
            reason,
            model_id: None,
            attribute: None,
            format: Some(self.feature.clone()),
            rule: Some(self.clause.id.to_owned()),
            location: String::new(),
            klass: None,
            detail: Some(self.line()),
        })
    }
}

// ---- Stable clause catalogue -------------------------------------------------

pub static MODEL_EXECUTABLE_DEFAULT: RefusalClause = RefusalClause::new(
    "model.executable-default",
    "Proc, lambda and delegated defaults are executable and have no declarative form; supply constants through DefaultBindings or resolve them with ExecutableDefaultBindings",
);
pub static MODEL_CUSTOM_METHOD: RefusalClause = RefusalClause::new(
    "model.custom-method",
    "executable with:/method/callback hooks are not portable; only declared serialization hook names travel; install host callbacks through SerializationHookBindings or the generated hook traits",
);
pub static MODEL_VALUE_TRANSFORMER: RefusalClause = RefusalClause::new(
    "model.value-transformer",
    "ValueTransformer classes and executable transform rules are not portable",
);
pub static MODEL_CONSOLIDATION: RefusalClause = RefusalClause::new(
    "model.consolidation",
    "consolidation maps and pattern chunking require Ruby host grouping and dispatch",
);
pub static MODEL_ORGANIZATION: RefusalClause = RefusalClause::new(
    "model.organization",
    "collection organization metadata requires Ruby host collection classes",
);
pub static MODEL_LIQUID: RefusalClause = RefusalClause::new(
    "model.liquid",
    "Liquid drops, mappings and indexed access are Ruby host features",
);
pub static MODEL_DELEGATE: RefusalClause = RefusalClause::new(
    "model.delegate",
    "delegated attribute mappings require Ruby host objects",
);
pub static MODEL_DERIVED_ATTRIBUTE: RefusalClause = RefusalClause::new(
    "model.derived-attribute",
    "derived (method-backed) attributes require Ruby host readers",
);
pub static MODEL_WHEN_ATTRIBUTE: RefusalClause = RefusalClause::new(
    "model.when-attribute",
    "when_attribute partition rules apply only to XML element and key-value mapping rules; attribute/content placements, custom hook combinations and mixed keyed/item partitions on one wire key are not portable",
);
pub static MODEL_VALUE_MAP: RefusalClause = RefusalClause::new(
    "model.value-map",
    "value_map conversions have no portable declaration; runtime state overrides need the trusted RuntimeValueMapOverrides binding or refuse with kv.runtime_value_map_override",
);
pub static MODEL_INHERITANCE_MERGE: RefusalClause = RefusalClause::new(
    "model.inheritance-merge",
    "Ruby inheritance and mapping-merge policies are not portable",
);
pub static MODEL_EVOLUTION: RefusalClause = RefusalClause::new(
    "model.evolution",
    "model evolution and versioning steps require Ruby host metadata",
);
pub static MODEL_EVOLUTION_EXECUTABLE: RefusalClause = RefusalClause::new(
    "model.evolution-executable",
    "executable evolution hooks (wire_merge with: blocks and detect_version blocks) are Ruby host code; declare static wire steps or supply EvolutionBindings::wire_merge / detect_version callbacks",
);
pub static MODEL_VALIDATION_FRAMEWORK: RefusalClause = RefusalClause::new(
    "model.validation-framework",
    "the Ruby validation profile/rule/report/remediation framework is not implemented",
);
pub static MODEL_RUNTIME_REGISTER: RefusalClause = RefusalClause::new(
    "model.runtime-register",
    "runtime register mutation requires Ruby host type-registry objects",
);
pub static MODEL_NAMESPACE_BINDING: RefusalClause = RefusalClause::new(
    "model.namespace-binding",
    "live namespace binding objects require Ruby host classes",
);
pub static MODEL_TYPE_RESOLVER: RefusalClause = RefusalClause::new(
    "model.type-context",
    "custom type resolver/context fallbacks and live substitutions are Ruby host mechanisms",
);
pub static MODEL_CUSTOM_COLLECTION: RefusalClause = RefusalClause::new(
    "model.custom-collection",
    "custom collection classes need a trusted type binding; Ruby collection methods are host-only",
);
pub static MODEL_IMPERATIVE_ELEMENT_ORDER: RefusalClause = RefusalClause::new(
    "model.imperative-element-order",
    "imperative element_order and ordered callbacks have no declarative equivalent",
);
pub static MODEL_TYPE_REFERENCE: RefusalClause = RefusalClause::new(
    "model.type-reference",
    "Type::Reference resolves model instances through the Ruby host Store; install a host reference callback or carry plain string keys",
);
pub static TYPE_UNINITIALIZED_CLASS_GUARD: RefusalClause = RefusalClause::new(
    "type.uninitialized-class-guard",
    "the Ruby class allocation guard is host allocation behavior, not a portable value type",
);
pub static LIBRARY_NATIVE_BRIDGE: RefusalClause = RefusalClause::new(
    "library.native-bridge",
    "the Ruby-side native seam converts models and mappings to the plan wire and hydrates/emits through the bundled extension; the portable contract is the plan wire and the host callback bridge",
);
pub static HOST_PROTOCOL: RefusalClause = RefusalClause::new(
    "host.protocol",
    "the host callback protocol version does not match or the reply is not part of the versioned contract",
);

// ---- Scalar value host boundaries (#220) ------------------------------------

pub static TYPE_BOOLEAN_HOST_VALUE: RefusalClause = RefusalClause::new(
    "type.boolean.host-value",
    "Ruby Boolean.cast keeps values outside the truthy/falsey lexical sets as their original type; a typed Rust bool cannot hold them",
);
pub static TYPE_FLOAT_NON_FINITE: RefusalClause = RefusalClause::new(
    "type.float.non-finite",
    "Ruby Float::NAN and Float::INFINITY have no portable float wire form; non-finite YAML/TOML/XML scalars are refused by name",
);
pub static TYPE_STRING_HOST_OBJECT: RefusalClause = RefusalClause::new(
    "type.string.host-object",
    "arbitrary Ruby class objects reach String.cast through their Ruby to_s/inspect methods; only neutral wire values coerce portably",
);
pub static TYPE_SCALAR_STRUCTURED_PASSTHROUGH: RefusalClause = RefusalClause::new(
    "type.scalar.structured-passthrough",
    "Ruby native value types (String, Integer, Float, Symbol) keep structured Hash documents verbatim (lutaml#1114); typed Rust scalar fields refuse them",
);
pub static TYPE_SYMBOL_YAML_NATIVE: RefusalClause = RefusalClause::new(
    "type.symbol.yaml-native",
    "Ruby YAML emits a native Symbol scalar (:name); the portable YAML codec writes the JSON-wire :name: string spelling and reads native :name scalars",
);
pub static TYPE_HASH_XML_COMPLEX: RefusalClause = RefusalClause::new(
    "type.hash.xml-complex",
    "Ruby MappingHash attribute shapes, repeated-key arrays and a text-only hash root have no portable NeutralHash form; element text normalization is supported",
);
pub static TYPE_HASH_ROOT_TEXT: RefusalClause = RefusalClause::new(
    "type.hash.root-text",
    "a hash value whose Ruby text-node normalization is a bare String ({\"text\" => string}) has no typed NeutralHash form",
);
pub static TYPE_DECIMAL_TOML_EMIT: RefusalClause = RefusalClause::new(
    "type.decimal.toml-emit",
    "Ruby TOML's teptris emitter cannot dump BigDecimal; the generated TOML codec refuses decimal output by name",
);
pub static TYPE_INTEGER_TOML_BIGNUM: RefusalClause = RefusalClause::new(
    "type.integer.toml-bignum",
    "Ruby TOML's teptris emitter cannot dump Integers outside signed 64-bit; the generated TOML codec refuses them by name",
);
pub static TYPE_VALUE_RUBY_OVERRIDE: RefusalClause = RefusalClause::new(
    "type.value.ruby-override",
    "custom Ruby Value subclass cast/serialize/format-serializer overrides have no portable declaration; supply a trusted TypeBinding or declared base+facets",
);

pub static FORMAT_CUSTOM_ADAPTER: RefusalClause = RefusalClause::new(
    "format.custom-adapter",
    "custom format declaration has no bound adapter; register a CustomAdapter or a grammar lens",
);
pub static FORMAT_CUSTOM_ADAPTER_RUBY_HOST: RefusalClause = RefusalClause::new(
    "format.custom-adapter.ruby-host",
    "Ruby runtime adapter-class registration and arbitrary Ruby adapter classes require the Ruby host; bind a compiled CustomAdapter with RegistryBuilder::register_custom instead",
);
pub static FORMAT_UNSUPPORTED: RefusalClause = RefusalClause::new(
    "format.unsupported",
    "the format is not one of the supported lutaml-rs serialization formats (xml, json, yaml, yamls, jsonl, toml, hash, lml)",
);
pub static FORMAT_RDF_HOST_BINDING: RefusalClause = RefusalClause::new(
    "format.rdf.host-binding",
    "RDF subject and member-link Procs are Ruby host code; declare a {attribute} subject template or install a named host binding",
);
pub static FORMAT_YAMLLD_REPRESENTATION_OPTIONS: RefusalClause = RefusalClause::new(
    "format.yamlld.representation-options",
    "Ruby YAML-LD generation forwards Psych dump/representation options (indentation, line_width, canonical, header); indentation, line_width and header are wired through yeptris EmitOptions, while canonical (libyaml canonical form), folded-block line_width and chomped explicit literal indentation indicators need yeptris emitter capabilities that do not exist",
);
pub static FORMAT_YAML_REPRESENTATION_OPTIONS: RefusalClause = RefusalClause::new(
    "format.yaml.representation-options",
    "Ruby YAML generation over the standard Psych adapter forwards dump/representation options (indentation, line_width, canonical, header); indentation, line_width and header are wired through yeptris EmitOptions, while canonical (libyaml canonical form), folded-block line_width and chomped explicit literal indentation indicators need yeptris emitter capabilities that do not exist",
);
pub static FORMAT_ENGINE_SELECTION_RUBY_ENGINE: RefusalClause = RefusalClause::new(
    "format.engine-selection.ruby-engine",
    "Ruby-gem-only adapter engines (oj, multi_json, tomlib, toml_rb, nokogiri, rexml) run only inside the Ruby host; Rust selects a compiled native lane or host codec",
);
pub static XML_EXTERNAL_DOCTYPE_STATE: RefusalClause = RefusalClause::new(
    "xml.external-doctype-state",
    "parsed PUBLIC/SYSTEM DOCTYPE and external entity declaration state require non-validating external-reference parsing from moxml-rs, which is not available in the Rust 1.85-compatible engine release (moxml/moxml-rs#124); explicit to_xml(doctype:) emission, minimal DOCTYPE and internal-subset parsing are supported",
);
pub static XML_RAW_UNBOUND_PREFIX: RefusalClause = RefusalClause::new(
    "xml.raw-unbound-prefix",
    "raw fragments whose namespace prefix is not declared in the fragment or an enclosing model namespace cannot be represented by moxml-rs; declare the namespace in the fragment",
);
pub static XML_PLAN_LANE: RefusalClause = RefusalClause::new(
    "xml.plan-lane",
    "raw rules, map_all raw mappings, processing_instruction mappings and namespace schema_location metadata execute on the generated XML codecs and the document-state API; the neutral XML plan lane has no row for them",
);
pub static XML_PREFIX_OVERRIDE: RefusalClause = RefusalClause::new(
    "xml.prefix-override",
    "Ruby to_xml(prefix:)/use_prefix default-namespace and custom-prefix override heuristics are not ported; the portable wire's explicit namespace mode and prefix are authoritative",
);

pub static STREAM_FULL_TREE_REQUIRED: RefusalClause = RefusalClause::new(
    "stream.full-tree-required",
    "the requested streaming shape has no record boundary and requires whole-tree resolution (single-document json/yaml/toml/hash plans, or xml without a declared record element)",
);
pub static STREAM_LANE_UNAVAILABLE: RefusalClause = RefusalClause::new(
    "stream.lane-unavailable",
    "the format's native streaming lane is not compiled into this build (enable the yaml feature for YAMLS streams; XML streams need a native build with the moxml-backed XML engine)",
);
pub static STREAM_XML_UNSUPPORTED_ROOT_CONTENT: RefusalClause = RefusalClause::new(
    "stream.xml.unsupported-root-content",
    "xml root attributes, mixed root text and non-record root sibling elements have no record-level representation; nested record paths require whole-tree resolution",
);
pub static STREAM_XML_WRAPPER_EMIT: RefusalClause = RefusalClause::new(
    "stream.xml.wrapper-emit",
    "wrapper-framed xml emission is not implemented by the streaming record writer; records emit as standalone XML documents through the engine XmlWriter streaming sink, or through the batch lane",
);

// ---- Library host-only boundaries (#226) ------------------------------------

pub static LIQUID_TEMPLATE: RefusalClause = RefusalClause::new(
    "liquid.template",
    "Liquid template rendering requires a host Liquid engine; the portable subset projects drop values and renders through a LiquidTemplateRenderer callback",
);
pub static LIQUID_CUSTOM_DROP: RefusalClause = RefusalClause::new(
    "liquid.custom-drop",
    "custom Liquid drop classes (liquid_class) are Ruby host classes; declare portable drop mappings instead",
);
pub static LIQUID_INDEXED_ACCESS: RefusalClause = RefusalClause::new(
    "liquid.indexed-access",
    "Liquid::IndexedAccess delegates bracket lookup to a Ruby-defined [] method; declare a portable indexed-access binding or supply the host callback",
);
pub static PATH_MODEL_EXTENSION: RefusalClause = RefusalClause::new(
    "path.model-extension",
    "Lutaml::Path::ModelExtensions#at mutates live Lutaml::Serializable Ruby instances; the portable Lens/View operates on neutral Value documents",
);
pub static FORMAT_VFORMAT_MAPPING_DSL: RefusalClause = RefusalClause::new(
    "vformat.mapping-dsl",
    "the vformat do mapping DSL, Transform and Adapter are Ruby model declarations; portable codecs read and write the content-line document graph",
);
pub static FORMAT_VOBJECT_MAPPING_DSL: RefusalClause = RefusalClause::new(
    "vobject.mapping-dsl",
    "the vobject do mapping DSL compiler and Transform are Ruby model declarations; portable codecs read and write the component tree",
);
pub static FORMAT_VCARD_HOST_CLASSES: RefusalClause = RefusalClause::new(
    "vcard.host-classes",
    "Ruby Lutaml::Vcard model classes are host-side model definitions; the portable typed Card/Property/Name/Organization/Address models cover the shipped mappings",
);
pub static STORE_ADAPTER_FILESYSTEM: RefusalClause = RefusalClause::new(
    "store.adapter.filesystem",
    "the filesystem adapter uses host flock/locking and percent-encoded host paths",
);
pub static STORE_ADAPTER_SQLITE: RefusalClause = RefusalClause::new(
    "store.adapter.sqlite",
    "the SQLite adapter binds the host sqlite3 driver",
);
pub static STORE_DATABASE_STORE: RefusalClause = RefusalClause::new(
    "store.database_store",
    "DatabaseStore materializes Ruby Serializable classes and polymorphic constants",
);
pub static STORE_PACKAGE_STORE: RefusalClause = RefusalClause::new(
    "store.package_store",
    "PackageStore and package transports use rubyzip and archive host IO",
);
pub static STORE_HTTP_CACHE: RefusalClause = RefusalClause::new(
    "store.http_cache",
    "HttpCache is an HTTP client integration around the Ruby Net/HTTP stack",
);
pub static STORE_SOURCE_REPOSITORY: RefusalClause = RefusalClause::new(
    "store.source.repository",
    "Source, Repository and Mirror read host HTTP, directory and zip transports",
);
pub static STORE_FORMAT_SERIALIZERS: RefusalClause = RefusalClause::new(
    "store.format_serializers",
    "format serializers dispatch over Ruby Marshal/YAML/XML model adapters",
);
pub static STORE_COMPRESSION: RefusalClause = RefusalClause::new(
    "store.compression",
    "compression binds host zlib/gzip stream helpers",
);

/// Every named clause in the catalogue, for enumeration and tests.
pub static REFUSAL_CLAUSES: &[&RefusalClause] = &[
    &MODEL_EXECUTABLE_DEFAULT,
    &MODEL_CUSTOM_METHOD,
    &MODEL_VALUE_TRANSFORMER,
    &MODEL_CONSOLIDATION,
    &MODEL_ORGANIZATION,
    &MODEL_LIQUID,
    &MODEL_DELEGATE,
    &MODEL_DERIVED_ATTRIBUTE,
    &MODEL_WHEN_ATTRIBUTE,
    &MODEL_VALUE_MAP,
    &MODEL_INHERITANCE_MERGE,
    &MODEL_EVOLUTION,
    &MODEL_EVOLUTION_EXECUTABLE,
    &MODEL_VALIDATION_FRAMEWORK,
    &MODEL_RUNTIME_REGISTER,
    &MODEL_NAMESPACE_BINDING,
    &MODEL_TYPE_RESOLVER,
    &MODEL_CUSTOM_COLLECTION,
    &MODEL_IMPERATIVE_ELEMENT_ORDER,
    &MODEL_TYPE_REFERENCE,
    &TYPE_UNINITIALIZED_CLASS_GUARD,
    &LIBRARY_NATIVE_BRIDGE,
    &HOST_PROTOCOL,
    &TYPE_BOOLEAN_HOST_VALUE,
    &TYPE_FLOAT_NON_FINITE,
    &TYPE_STRING_HOST_OBJECT,
    &TYPE_SCALAR_STRUCTURED_PASSTHROUGH,
    &TYPE_SYMBOL_YAML_NATIVE,
    &TYPE_HASH_XML_COMPLEX,
    &TYPE_HASH_ROOT_TEXT,
    &TYPE_DECIMAL_TOML_EMIT,
    &TYPE_INTEGER_TOML_BIGNUM,
    &TYPE_VALUE_RUBY_OVERRIDE,
    &FORMAT_CUSTOM_ADAPTER,
    &FORMAT_CUSTOM_ADAPTER_RUBY_HOST,
    &FORMAT_UNSUPPORTED,
    &FORMAT_RDF_HOST_BINDING,
    &FORMAT_YAMLLD_REPRESENTATION_OPTIONS,
    &FORMAT_YAML_REPRESENTATION_OPTIONS,
    &FORMAT_ENGINE_SELECTION_RUBY_ENGINE,
    &XML_EXTERNAL_DOCTYPE_STATE,
    &XML_RAW_UNBOUND_PREFIX,
    &XML_PLAN_LANE,
    &XML_PREFIX_OVERRIDE,
    &STREAM_FULL_TREE_REQUIRED,
    &STREAM_LANE_UNAVAILABLE,
    &STREAM_XML_UNSUPPORTED_ROOT_CONTENT,
    &STREAM_XML_WRAPPER_EMIT,
    &LIQUID_TEMPLATE,
    &LIQUID_CUSTOM_DROP,
    &LIQUID_INDEXED_ACCESS,
    &PATH_MODEL_EXTENSION,
    &FORMAT_VFORMAT_MAPPING_DSL,
    &FORMAT_VOBJECT_MAPPING_DSL,
    &FORMAT_VCARD_HOST_CLASSES,
    &STORE_ADAPTER_FILESYSTEM,
    &STORE_ADAPTER_SQLITE,
    &STORE_DATABASE_STORE,
    &STORE_PACKAGE_STORE,
    &STORE_HTTP_CACHE,
    &STORE_SOURCE_REPOSITORY,
    &STORE_FORMAT_SERIALIZERS,
    &STORE_COMPRESSION,
];

// ---- Model and validation capability matrix ---------------------------------

pub static MODEL_CAPABILITIES: &[CapabilityEntry] = &[
    CapabilityEntry {
        id: "model.choices.v1",
        area: CapabilityArea::Model,
        title: "Explicit model choices v1",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/mod.rs",
            "src/portable/mod.rs",
            "tests/model_choices.rs",
            "tests/parity.rs",
            "tests/capability_parity.rs",
        ],
        scope: "Version 1 explicit validation groups (min/max/format/members), nested groups and the model.choices.v1 capability gate load, materialize and validate; codecs defer group checks.",
        aliases: &[
            "choice",
            "choices",
            "model.choice",
            "model.choices",
            "model.choices.v1",
        ],
    },
    CapabilityEntry {
        id: "model.enums",
        area: CapabilityArea::Model,
        title: "Enumeration values",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/defaults.rs",
            "src/generator/named_values.rs",
            "tests/named_enums.rs",
            "tests/generator.rs",
            "tests/capability_parity.rs",
        ],
        scope: "Attribute `values` metadata is type-checked, deduplicated, default-checked and emitted as named enum values.",
        aliases: &["enum", "enums", "enumeration", "enum-values", "values"],
    },
    CapabilityEntry {
        id: "model.facets",
        area: CapabilityArea::Model,
        title: "Facets and restrictions",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/portable/mod.rs",
            "src/lml/validate/defaults.rs",
            "src/lml/validate/graph.rs",
            "src/values/facets.rs",
            "src/generator/named_values.rs",
            "src/generator/mod.rs",
            "tests/portable.rs",
            "tests/lml.rs",
            "tests/values.rs",
            "tests/parity.rs",
            "tests/validation_parity.rs",
            "tests/support/parity_validation.rs",
            "tests/fixtures/validation_parity/cases.json",
            "tests/fixtures/validation_parity/generate.rb",
            "tests/capability_parity.rs",
        ],
        scope: "Pattern, white_space (preserve/replace/collapse), length/min_length/max_length, total/fraction digits, ordered numeric/temporal bounds and enumeration facets validate declarations and checked defaults and are enforced at runtime by generated named values (with cast-time white_space normalization). Layer-1 attribute constraints (`attributes[].facets`, including Ruby's `min`, `max`, `signed`, `min_length`, `max_length` and `pattern` options) merge conjunctively with Layer-2 named value facets and share the generated validator; applicability guards, empty intervals and unparseable bounds are named declaration refusals. Patterns follow Ruby's `Regexp#match?` semantics (unanchored runtime match, line-boundary `^`/`$`, ASCII Perl classes, Unicode POSIX brackets, (`?m`) dot-all, `\\A`/`\\z`/`\\Z`); Onigmo-only lookaround, backreferences, atomic groups and possessive quantifiers refuse by name. Layer-1 attribute facets require a portable lexical scalar and cannot be combined with attribute `values` or trusted-bound custom types.",
        aliases: &[
            "facets",
            "restriction",
            "restrictions",
            "pattern",
            "white-space",
            "restriction.length",
            "restriction.min-length",
            "restriction.max-length",
            "restriction.pattern",
            "restriction.min-inclusive",
            "restriction.max-inclusive",
            "restriction.min-exclusive",
            "restriction.max-exclusive",
            "restriction.total-digits",
            "restriction.fraction-digits",
            "restriction.white-space",
        ],
    },
    CapabilityEntry {
        id: "model.constraints",
        area: CapabilityArea::Model,
        title: "Validation and cardinality",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/mod.rs",
            "src/lml/validate/defaults.rs",
            "src/plan/mod.rs",
            "tests/lml.rs",
            "tests/model_choices.rs",
            "tests/capability_parity.rs",
        ],
        scope: "Required attributes, declared collection min/max bounds, enum membership, choice bounds and plan-time required/type checks are enforced.",
        aliases: &[
            "validation",
            "constraints",
            "cardinality",
            "required",
            "bounded-collections",
        ],
    },
    CapabilityEntry {
        id: "model.defaults",
        area: CapabilityArea::Model,
        title: "Declarative defaults",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/defaults.rs",
            "src/portable/mod.rs",
            "src/generator/mod.rs",
            "tests/lml.rs",
            "tests/portable.rs",
            "tests/plan_executor.rs",
        ],
        scope: "Typed neutral defaults (including null and collection defaults) validate against the declared type, enum and facets, and apply through plan absent actions.",
        aliases: &["defaults", "default"],
    },
    CapabilityEntry {
        id: "model.collections",
        area: CapabilityArea::Model,
        title: "Collections",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/lml/validate/defaults.rs",
            "src/portable/plan.rs",
            "tests/collection_sorting.rs",
            "tests/collections_lazy.rs",
            "tests/serialization_lanes.rs",
            "tests/capability_parity.rs",
        ],
        scope: "Bounded collections, initialize_empty, scalar/model collections, child maps and declarative sorting in generated plan rows are supported. Unread collections stay Presence::Absent (the portable analogue of Ruby's lazy sentinel) and each instance owns its collection values; Ruby Collection class methods remain host-only under custom-collections.",
        aliases: &["collections", "collection"],
    },
    CapabilityEntry {
        id: "model.collections.sorting",
        area: CapabilityArea::Model,
        title: "Declarative collection sorting",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/defaults.rs",
            "src/generator/mod.rs",
            "tests/collection_sorting.rs",
            "tests/yaml.rs",
            "tests/toml.rs",
            "tests/parity.rs",
        ],
        scope: "Stable sorting by a scalar string/token/integer member with asc/desc, input_order ties and last missing is supported in generated JSON, XML, YAML, TOML, Hash and LML codecs and plan rows; Ruby-proc ordering and collection class methods remain Ruby host features.",
        aliases: &["collections.sorting", "collection-sorting"],
    },
    CapabilityEntry {
        id: "model.namespace",
        area: CapabilityArea::Model,
        title: "XML namespaces",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/portable/mod.rs",
            "src/plan/xml.rs",
            "src/lml/validate/mapping.rs",
            "tests/portable.rs",
            "tests/serialization_lanes.rs",
            "tests/capability_parity.rs",
        ],
        scope: "inherit/unqualified/uri namespace modes, effective rule namespaces and prefixed XML plan rows resolve as declared.",
        aliases: &["namespace", "namespaces", "xml.namespaces"],
    },
    CapabilityEntry {
        id: "model.polymorphism",
        area: CapabilityArea::Model,
        title: "Polymorphism and discriminators",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/graph.rs",
            "src/portable/bindings.rs",
            "src/portable/plan.rs",
            "src/plan/mod.rs",
            "src/executor/hydrate.rs",
            "src/executor/emit.rs",
            "src/generator/mod.rs",
            "src/codecs/mod.rs",
            "tests/portable.rs",
            "tests/plan_executor.rs",
            "tests/generator.rs",
            "tests/json.rs",
            "tests/parity.rs",
            "tests/capability_parity.rs",
            "tests/fixtures/polymorphic_map_bundle.json",
            "tests/fixtures/polymorphic_scalar_bundle.json",
            "tests/fixtures/polymorphic_scalar_cases.json",
        ],
        scope: "Declared and rule-level discriminator case maps, static class maps, class-level key-value `polymorphic_map` forms (concrete member plans and hoisted typed discriminators, with Ruby-strict missing/unknown rejection), attribute-level polymorphic list scalar members (`scalar_members`: non-object items hydrate/emit as scalars alongside model objects in KV plan rows and portable runtimes, with one scalar member supported by generated models/codecs; multiple scalar members refuse in generated codecs) and trusted dynamic polymorphic bindings hydrate and emit through plan rows. XML class-level `polymorphic_map` rows remain refused by name; XML mappings targeting an attribute with `scalar_members` refuse with an explicit unsupported-mapping diagnostic.",
        aliases: &[
            "polymorphism",
            "polymorphic",
            "discriminator",
            "polymorphic-map",
            "polymorphic-bindings",
        ],
    },
    CapabilityEntry {
        id: "model.custom-initialize",
        area: CapabilityArea::Model,
        title: "Custom initializer marker",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/mod.rs",
            "src/portable/mod.rs",
            "src/generator/mod.rs",
            "tests/portable.rs",
            "tests/generator.rs",
            "tests/lml.rs",
        ],
        scope: "The `custom_initialize: true` marker loads, checksums, materializes and emits the named construction stub; no initializer body is executed or exported.",
        aliases: &["custom-initialize", "custom_initialize"],
    },
    CapabilityEntry {
        id: "model.bindings",
        area: CapabilityArea::Model,
        title: "Trusted bindings",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/portable/bindings.rs",
            "src/portable/host.rs",
            "src/portable/mod.rs",
            "tests/portable.rs",
            "tests/capability_parity.rs",
        ],
        scope: "DefaultBindings constants and PolymorphicBindings dynamic case tables are validated, matched by name and refused when malformed or unused; ExecutableDefaultBindings, EvolutionBindings and SerializationHookBindings provide the host-callback contracts for callable defaults, executable evolution bodies and named serialization hooks, refusing by clause when unbound.",
        aliases: &["bindings", "default-bindings", "polymorphic-bindings"],
    },
    CapabilityEntry {
        id: "model.registers",
        area: CapabilityArea::Model,
        title: "Registers",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/generator/mod.rs",
            "src/portable/mod.rs",
            "tests/register_resolution.rs",
            "tests/capability_parity.rs",
        ],
        scope: "Model@register identifiers select declared models and mappings; same-name models in different registers receive deterministic generated names.",
        aliases: &["register", "registers", "register-resolution"],
    },
    CapabilityEntry {
        id: "model.type-substitution",
        area: CapabilityArea::Model,
        title: "Type substitutions",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/graph.rs",
            "src/lml/mod.rs",
            "tests/register_resolution.rs",
        ],
        scope: "Bundle-level type_substitutions rewrite model references and discriminator cases inside one register; cross-register or dangling substitutions refuse.",
        aliases: &["type-substitution", "type_substitutions"],
    },
    CapabilityEntry {
        id: "model.sequence",
        area: CapabilityArea::Model,
        title: "XML sequence and choice compositors",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/lml/validate/mapping.rs",
            "src/portable/plan.rs",
            "src/xml/reader_emitter.rs",
            "src/xml/moxml_binding.rs",
            "tests/lml.rs",
            "tests/sequence_parity.rs",
            "tests/fixtures/sequence_parity/bundle.json",
            "tests/fixtures/sequence_parity/cases.json",
        ],
        scope: "XML sequence/choice compositor declarations validate and lower into ordered XML plan rows; generated XML codecs record child element order and enforce Ruby's positional sequence rules (IncorrectSequenceError messages, optional members, zero-minimum collections and nested choice bounds) against Ruby baseline fixtures. Plan-graph/executor positional validation and composite-sequence writing remain open.",
        aliases: &["sequence", "xml.sequence", "xml.choice", "compositors"],
    },
    CapabilityEntry {
        id: "model.ordered-content",
        area: CapabilityArea::Model,
        title: "Ordered content descriptor",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/mod.rs",
            "src/lml/mod.rs",
            "src/xml/projection.rs",
            "tests/lml.rs",
            "tests/lml_pipeline.rs",
            "tests/model_semantics_parity.rs",
            "tests/xml_runtime.rs",
        ],
        scope: "The versioned ordered_content descriptor (`__lml_content`, version 1) validates, checksums and validates instance mixed-content tokens: indices, duplicates, scalars, member kinds, namespace identity and attribute order. Token lists must cover every mapped member occurrence; omission refuses instead of regrouping (Ruby's LML capture appends later-added members).",
        aliases: &["ordered-content", "ordered_content", "mixed-content"],
    },
    CapabilityEntry {
        id: "model.value-policy",
        area: CapabilityArea::Model,
        title: "Absent/null/value policy",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/plan/mod.rs",
            "src/portable/plan.rs",
            "src/codecs/mod.rs",
            "tests/plan_executor.rs",
            "tests/portable.rs",
            "tests/render_policy_matrix.rs",
            "tests/value_policy.rs",
        ],
        scope: "Absent actions, explicit null vs absent, the Ruby render policy matrix (omit/as_nil/as_empty/as_blank with key-value, TOML and XML validation rules, including the XML nil-slot as_empty refusal), default provenance, whole-value custom value types and union member selection are represented; the YAML and TOML generated codecs replay the Ruby render-policy corpus. XML compiled plan rows and plan-graph unions remain open under model.union.",
        aliases: &[
            "value-policy",
            "render-nil",
            "render-empty",
            "render-default",
            "render-policy",
        ],
    },
    CapabilityEntry {
        id: "model.serialization-hooks",
        area: CapabilityArea::Model,
        title: "Named serialization hooks",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/portable/bindings.rs",
            "src/portable/host.rs",
            "src/plan/mod.rs",
            "src/codecs/mod.rs",
            "src/xml/emitter.rs",
            "tests/portable.rs",
            "tests/lml.rs",
            "tests/json.rs",
            "tests/xml_hooks.rs",
            "tests/fixtures/nested_hooks_bundle.json",
            "tests/fixtures/nested_xml_hooks_bundle.json",
        ],
        scope: "Hook names travel without bodies; every declared directional hook slot refuses by key and name until the consumer installs it. Nested hooked models carry the aggregate hook context in generated JSON (`JsonHooks`) and XML (`XmlHooks`) codecs; hook bodies remain consumer/Ruby host code. SerializationHookBindings is the host-callback table for portable hook execution and refuses an unbound hook with clause model.custom-method.",
        aliases: &["serialization-hooks", "custom-hooks", "handwritten-serialization"],
    },
    CapabilityEntry {
        id: "model.type-resolution",
        area: CapabilityArea::Model,
        title: "Declared type resolution",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/graph.rs",
            "src/portable/mod.rs",
            "src/generator/mod.rs",
            "src/generator/named_values.rs",
            "src/resolution.rs",
            "tests/parity.rs",
            "tests/type_resolution.rs",
        ],
        scope: "Builtin, model, named value and register IDs resolve and validate refs; unbound facet-backed named values realize as generated newtypes while explicit trusted bindings take precedence; the portable TypeRegistry/TypeContext/TypeResolver implement primary-registry, substitution and ordered fallback-chain resolution with available-type diagnostics. Ruby class objects, const_get materialization and live context lookups remain host-only.",
        aliases: &["type-resolution", "type-resolver"],
    },
    CapabilityEntry {
        id: "model.custom-collection",
        area: CapabilityArea::Model,
        title: "Custom collection classes",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&MODEL_CUSTOM_COLLECTION),
        evidence: &[
            "src/portable/mod.rs",
            "src/portable/plan.rs",
            "src/host.rs",
            "tests/parity.rs",
            "tests/collections_lazy.rs",
            "tests/host_bridge.rs",
        ],
        scope: "Ruby-host-only: a named collection class travels as collection.class and requires a trusted binding; the bound class is metadata only because Ruby collection methods have no portable executable form, so unbound and bound custom classes refuse with MissingTypeBinding. Host bridge (#228): the host.collection callback contract dispatches collection operations through an installed HostBridge and refuses unhandled calls with model.custom-collection.",
        aliases: &["custom-collections", "custom-collection", "custom-collection-class"],
    },
    CapabilityEntry {
        id: "model.executable-default",
        area: CapabilityArea::Model,
        title: "Proc/lambda/delegated defaults",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&MODEL_EXECUTABLE_DEFAULT),
        evidence: &["src/lml/validate/defaults.rs", "src/lml/validate/mod.rs", "src/portable/bindings.rs", "src/portable/host.rs", "src/host.rs", "src/executor/hydrate.rs", "tests/capability_parity.rs", "tests/portable.rs", "tests/host_bridge.rs"],
        scope: "Ruby-host-only: Proc, lambda and delegated defaults execute Ruby code and have no declarative form (Ruby's v2 exporter refuses them as `lambda_default`). Supply constants through DefaultBindings (`model.bindings`), or resolve callable defaults before validation with ExecutableDefaultBindings; an unresolved proc/lambda default refuses by clause model.executable-default. Host bridge (#228): an absent Set plan row with no static default consults a registered executable-default callback; unhandled calls refuse with model.executable-default.",
        aliases: &["proc-default", "lambda-default", "executable-default", "lambda_default"],
    },
    CapabilityEntry {
        id: "model.custom-method",
        area: CapabilityArea::Model,
        title: "Executable custom methods and callbacks",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&MODEL_CUSTOM_METHOD),
        evidence: &["src/lml/validate/mod.rs", "src/lml/validate/mapping.rs", "src/portable/host.rs", "src/host.rs", "src/plan/mod.rs", "src/executor/hydrate.rs", "src/executor/emit.rs", "tests/capability_parity.rs", "tests/portable.rs", "tests/host_bridge.rs"],
        scope: "Ruby-host-only: executable `with:`/method/callback bodies are Ruby host code and refuse by name; only declared `custom` hook names travel in the portable contract (see model.serialization-hooks). Host bridge (#228): the KV plan executor dispatches read and write hook slots through an installed HostBridge (direction-aware gate); without a handler the hook refuses with model.custom-method, and XML custom-method rows stay host-refused. Generated JSON/XML codecs install bodies through their generated hook traits; portable hook execution uses the SerializationHookBindings host-callback table, and an unbound hook refuses with clause model.custom-method.",
        aliases: &["custom-methods", "custom_methods", "with", "callback", "method-backed"],
    },
    CapabilityEntry {
        id: "model.value-transformer",
        area: CapabilityArea::Model,
        title: "ValueTransformer and executable transforms",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&MODEL_VALUE_TRANSFORMER),
        evidence: &["src/lml/validate/mod.rs", "src/lml/validate/mapping.rs", "src/host.rs", "src/executor/hydrate.rs", "src/executor/emit.rs", "tests/parity.rs", "tests/host_bridge.rs"],
        scope: "Ruby-host-only: ValueTransformer classes, proc/hash transforms and executable transform rules are Ruby code (Ruby's v2 exporter refuses them by name); declaration and rule transform keys refuse with the named clause. Value maps travel as the resolved `render` policy (see model.value-map). Host bridge (#228): import/export transform callbacks keyed by model, attribute and direction execute on KV plan rows; unhandled calls refuse with model.value-transformer.",
        aliases: &["value-transformer", "value_transformer", "transforms", "transform"],
    },
    CapabilityEntry {
        id: "model.union",
        area: CapabilityArea::Model,
        title: "Union types and union attributes",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/validate/defaults.rs",
            "src/generator/mod.rs",
            "src/codecs/mod.rs",
            "src/xml/reader_emitter.rs",
            "src/xml/writer_emitter.rs",
            "src/xml/moxml_binding.rs",
            "tests/parity.rs",
            "tests/union_parity.rs",
            "tests/fixtures/union_parity/bundle.json",
            "tests/fixtures/union_parity/cases.json",
        ],
        scope: "Declarative union type declarations select the first conforming scalar or model member in declared order; JSON/YAML/TOML/LML model codecs serialize and deserialize union values, and generated XML codecs select scalar or model members on element rules (model key coverage, widest fallback and nil-on-no-match for scalar fields) against Ruby baseline fixtures. XML compiled plan rows, plan-graph unions, XML attribute-position unions and collection nil items remain open.",
        aliases: &["union", "unions"],
    },
    CapabilityEntry {
        id: "model.consolidation",
        area: CapabilityArea::Model,
        title: "Consolidation maps",
        status: CapabilityStatus::Refused,
        clause: Some(&MODEL_CONSOLIDATION),
        evidence: &["src/lml/validate/mod.rs", "src/host.rs", "tests/model_semantics_parity.rs", "tests/host_bridge.rs"],
        scope: "Ruby-host-only (#139): consolidation maps and pattern chunking attach to Ruby Collection classes, group models and dispatch blocks; no portable LML declaration exists, so declarations refuse by name. Host bridge (#228): the host.consolidation callback contract dispatches group/dispatch operations and refuses unhandled calls with model.consolidation.",
        aliases: &["consolidation", "consolidations", "consolidation-map", "consolidate-map"],
    },
    CapabilityEntry {
        id: "model.organization",
        area: CapabilityArea::Model,
        title: "Collection organization",
        status: CapabilityStatus::Refused,
        clause: Some(&MODEL_ORGANIZATION),
        evidence: &["src/lml/validate/mod.rs", "src/host.rs", "tests/model_semantics_parity.rs", "tests/host_bridge.rs"],
        scope: "Ruby-host-only (#139): collection organization metadata names Ruby Collection classes and group classes; declarations refuse by name. Host bridge (#228): the host.organization callback contract dispatches organization operations and refuses unhandled calls with model.organization.",
        aliases: &["organization", "organizes", "organization-map"],
    },
    CapabilityEntry {
        id: "model.liquid",
        area: CapabilityArea::Model,
        title: "Liquid drops and templates",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/lml/validate/mod.rs",
            "src/portable/liquid.rs",
            "tests/liquid_drop.rs",
            "tests/liquid_parity.rs",
            "tests/fixtures/liquid_parity/cases.json",
            "tests/model_semantics_parity.rs",
            "docs/parity/libraries.adoc",
        ],
        scope: "Portable subset (#138, #226): declared attributes project into drop values, nested models and collections liquefy recursively, declarative attribute-only drop mappings add keys, bracket fetch returns the exposed value or nil, declarative indexed-access bindings resolve integer/string keys, and host template/indexed-access callbacks dispatch through LiquidTemplateRenderer/LiquidIndexAccess. Ruby custom drop classes (liquid.custom-drop), mappings to arbitrary Ruby methods, Liquid::IndexedAccess user-defined [] (liquid.indexed-access) and Liquid template rendering without a renderer (liquid.template) are Ruby host boundaries; liquid declarations refuse with clause model.liquid.",
        aliases: &[
            "liquid",
            "liquid-drops",
            "liquid-templates",
            "liquefiable",
            "liquid_class",
            "liquid-mapping",
        ],
    },
    CapabilityEntry {
        id: "model.delegate",
        area: CapabilityArea::Model,
        title: "Delegated mappings",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&MODEL_DELEGATE),
        evidence: &["src/lml/validate/mod.rs", "src/lml/validate/mapping.rs", "src/host.rs", "tests/capability_parity.rs", "tests/host_bridge.rs"],
        scope: "Ruby-host-only: delegated attribute mappings read and write live Ruby host objects and refuse by name; Ruby's v2 exporter refuses the `delegate` attribute option as `unsupported_mapping`. Host bridge (#228): the host.delegate callback contract dispatches read/write operations through an installed HostBridge and refuses unhandled calls with model.delegate.",
        aliases: &["delegate", "delegates", "delegated-default"],
    },
    CapabilityEntry {
        id: "model.derived-attribute",
        area: CapabilityArea::Model,
        title: "Derived attributes",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&MODEL_DERIVED_ATTRIBUTE),
        evidence: &["src/lml/validate/mod.rs", "src/host.rs", "tests/capability_parity.rs", "tests/host_bridge.rs"],
        scope: "Ruby-host-only: derived method-backed attributes require Ruby host readers and refuse by name. Host bridge (#228): the host.derived-attribute callback contract dispatches readers through an installed HostBridge and refuses unhandled calls with model.derived-attribute.",
        aliases: &["derived", "derived-attribute", "derived-attributes", "derived_attribute"],
    },
    CapabilityEntry {
        id: "model.when-attribute",
        area: CapabilityArea::Model,
        title: "when_attribute partitions",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/lml/validate/mapping.rs",
            "src/plan/mod.rs",
            "src/plan/xml.rs",
            "src/portable/plan.rs",
            "src/executor/hydrate.rs",
            "src/executor/emit.rs",
            "src/executor/xml.rs",
            "src/codecs/mod.rs",
            "src/xml/projection.rs",
            "src/xml/moxml_binding.rs",
            "tests/when_attribute_parity.rs",
            "tests/support/parity_when_attribute.rs",
            "docs/parity/model-formats.adoc",
        ],
        scope: "The portable LML v2 spelling is the expanded per-rule form (`when_attribute` maps wire attribute/key names to expected string values; `unmatched` is `drop` or `raise`). Validation, plan lowering and the native plan executor plus generated JSON/YAML/TOML/Hash/XML codecs partition XML element occurrences (including ordered/mixed interleaving tokens and polymorphic class dispatch composed on one rule), key-value array/object items, and keyed child_mappings/root_mappings entry values; a plain rule sharing the wire name claims the unclaimed complement, the discriminator pairs are re-emitted unless the value's own mapping writes them, and `unmatched: raise` refuses an unclaimed occurrence with UnknownDiscriminator. Attribute/content placements, custom hook combinations and mixed keyed/item partitions on one wire key remain refused by name.",
        aliases: &["when-attribute", "when_attribute", "when-attribute-partition"],
    },
    CapabilityEntry {
        id: "model.value-map",
        area: CapabilityArea::Model,
        title: "value_map conversions",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/plan/mod.rs",
            "src/portable/plan.rs",
            "src/executor/mod.rs",
            "src/executor/hydrate.rs",
            "src/executor/emit.rs",
            "src/codecs/mod.rs",
            "tests/portable.rs",
            "tests/json.rs",
            "tests/fixtures/render_policy_bundle.json",
        ],
        scope: "Ruby's v2 exporter resolves from/to value_map declarations into a rule `render` policy (nil/empty/default); the portable KV plan and generated JSON codecs execute that policy and match Ruby baseline cases. Static `value_map` from/to tables also execute on KV plan rows. Runtime state overrides use the trusted RuntimeValueMapOverrides table on the Executor during hydration (nil/empty/omitted actions, matched to Ruby's from_hash options); without the table a runtime override refuses with the named `kv.runtime_value_map_override` clause. A raw rule-level `value_map` key is not part of Ruby's v2 contract and refuses with `model.value-map` (a complete from/to map makes Ruby's v2 exporter raise KeyError).",
        aliases: &["value-map", "value_map", "value-map-override"],
    },
    CapabilityEntry {
        id: "model.inheritance-merge",
        area: CapabilityArea::Model,
        title: "Inheritance and mapping merge policy",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/lml/validate/mod.rs",
            "src/lml/validate/mapping.rs",
            "src/portable/plan.rs",
            "tests/fixtures/inheritance_bundle.json",
            "tests/portable.rs",
        ],
        scope: "Ruby class inheritance and mapping merge resolve before export: the Ruby v2 exporter flattens inherited attributes and rules into the child model declaration, which Rust validates, materializes, plans and emits (Ruby-matched fixture). Direct `inherits`/`parent`/`mapping_merge` declarations have no portable form and refuse by name with `model.inheritance-merge`; live Ruby class inheritance remains host-side.",
        aliases: &["inheritance", "mapping-merge", "mapping_merge", "inherits"],
    },
    CapabilityEntry {
        id: "model.evolution",
        area: CapabilityArea::Model,
        title: "Model evolution and versioning",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/lml/validate/mod.rs",
            "src/lml/validate/graph.rs",
            "src/portable/evolution.rs",
            "src/portable/host.rs",
            "src/portable/plan.rs",
            "tests/portable.rs",
            "tests/fixtures/evolution_bundle.json",
            "tests/fixtures/evolution_cases.json",
        ],
        scope: "Declarative `evolution` descriptors (wire_rename, wire_move, wire_merge over hash values, wire_drop), evolution chains and the PortableRuntime evolve/evolve_json path execute and match Ruby baseline cases; the caller's source document is never mutated. Executable `wire_merge with:` blocks and `detect_version` blocks execute through the EvolutionBindings host-callback contract (evolve_json_with_bindings) or refuse by name (see model.evolution-executable).",
        aliases: &["evolution", "model-evolution", "versioning", "model-versions"],
    },
    CapabilityEntry {
        id: "model.evolution-executable",
        area: CapabilityArea::Model,
        title: "Executable evolution hooks",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&MODEL_EVOLUTION_EXECUTABLE),
        evidence: &["src/lml/validate/mod.rs", "src/portable/evolution.rs", "src/portable/host.rs", "src/portable/plan.rs", "src/host.rs", "tests/capability_parity.rs", "tests/host_bridge.rs", "tests/portable.rs"],
        scope: "Ruby-host-only: `wire_merge with:` blocks and `detect_version` blocks execute Ruby code; declare static wire steps instead, or supply host callbacks through EvolutionBindings (wire_merge keyed by target model and destination key, detect_version resolving an omitted source model). An unbound executable step refuses with clause model.evolution-executable. Host bridge (#228): the host.evolution-hook callback contract dispatches executable steps and refuses unhandled calls with model.evolution-executable.",
        aliases: &["evolution-executable", "wire-merge-with", "detect-version"],
    },
    CapabilityEntry {
        id: "model.validation-framework",
        area: CapabilityArea::Model,
        title: "Validation profiles and reports",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/validation.rs",
            "tests/validation_framework.rs",
            "tests/fixtures/validation_framework/expected.json",
        ],
        scope: "Portable `lutaml_rs::validation` ports the Ruby framework: Issue/LayerResult/Report/RemediationResult wire shapes (matched to Ruby baseline JSON), Context, Registry, YAML Profile loading and import/cycle resolution, the Rule and Remediation traits with Ruby's `issue` override keywords (`severity:`, `code:`, location/line/suggestion), validate/validate_with_profile and strict error aggregation. Ruby subclass file auto-discovery (`Registry.auto_discover`) is an explicit named `ValidationFrameworkError::HostOnly` boundary; the LML document member `validation_framework` has no Ruby v2 slot and refuses with `model.validation-framework`.",
        aliases: &["validation-framework", "validation-profiles", "validation_profile", "remediation", "validations"],
    },
    CapabilityEntry {
        id: "model.runtime-register",
        area: CapabilityArea::Model,
        title: "Runtime register mutation",
        status: CapabilityStatus::Refused,
        clause: Some(&MODEL_RUNTIME_REGISTER),
        evidence: &[
            "src/lml/validate/graph.rs",
            "src/host.rs",
            "tests/register_resolution.rs",
            "tests/model_semantics_parity.rs",
            "tests/host_bridge.rs",
        ],
        scope: "Ruby-host-only (#140): dynamic registration mutates Ruby's live type registry; bundle-level runtime_register declarations refuse by name and registers travel as Model@register declarations. Host bridge (#228): the host.runtime-register callback contract dispatches live register operations and refuses unhandled calls with model.runtime-register.",
        aliases: &["register.runtime", "runtime-register", "runtime_register"],
    },
    CapabilityEntry {
        id: "model.namespace-binding",
        area: CapabilityArea::Model,
        title: "Live namespace binding objects",
        status: CapabilityStatus::Refused,
        clause: Some(&MODEL_NAMESPACE_BINDING),
        evidence: &[
            "src/lml/validate/graph.rs",
            "src/host.rs",
            "tests/register_resolution.rs",
            "tests/model_semantics_parity.rs",
            "tests/host_bridge.rs",
        ],
        scope: "Ruby-host-only (#140): live namespace binding objects require Ruby namespace classes and the global registry; namespaces travel as URIs and prefixes, and namespace_binding declarations refuse by name. Host bridge (#228): the host.namespace-binding callback contract dispatches live binding lookups and refuses unhandled calls with model.namespace-binding.",
        aliases: &["namespace.ruby-binding", "namespace-binding", "namespace_binding"],
    },
    CapabilityEntry {
        id: "model.type-context",
        area: CapabilityArea::Model,
        title: "Type contexts and resolver fallbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/lml/validate/mod.rs",
            "src/resolution.rs",
            "tests/type_resolution.rs",
            "tests/model_semantics_parity.rs",
        ],
        scope: "Portable subset (#140): TypeRegistry, immutable TypeContext (isolated/derived, ordered fallbacks), substitutions and TypeResolver mirror Ruby's primary -> substitutions -> fallbacks -> legacy-builtin order with available-type diagnostics. Ruby class objects, const_get materialization and model contexts declarations remain host-only; contexts declarations refuse with clause model.type-context.",
        aliases: &["context", "contexts", "type-context", "type-resolver", "type_context"],
    },
    CapabilityEntry {
        id: "model.imperative-element-order",
        area: CapabilityArea::Model,
        title: "Imperative element order",
        status: CapabilityStatus::Refused,
        clause: Some(&MODEL_IMPERATIVE_ELEMENT_ORDER),
        evidence: &[
            "src/lml/validate/mod.rs",
            "src/lml/validate/mapping.rs",
            "src/lml/mod.rs",
            "src/host.rs",
            "tests/model_semantics_parity.rs",
            "tests/xml_runtime.rs",
            "tests/host_bridge.rs",
        ],
        scope: "Ruby-host-only (#142): imperative element_order and ordered callbacks have no declarative equivalent and refuse by name; declarative ordered_content (model.ordered-content) carries per-instance order as tokens instead. Host bridge (#228): the host.imperative-element-order callback contract dispatches ordered callbacks and refuses unhandled calls with model.imperative-element-order.",
        aliases: &["element-order", "element_order", "imperative-element-order", "ordered-callback"],
    },
    CapabilityEntry {
        id: "model.type-reference",
        area: CapabilityArea::Model,
        title: "Type::Reference model references",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&MODEL_TYPE_REFERENCE),
        evidence: &[
            "src/host.rs",
            "src/contracts.rs",
            "src/executor/cast.rs",
            "src/values/lexical.rs",
            "src/portable/mod.rs",
            "tests/plan_executor.rs",
            "tests/values.rs",
            "tests/host_bridge.rs",
        ],
        scope: "Ruby-host-only: Type::Reference resolves model instances through Lutaml::Model::Store and carries `ref: [model, key]` attribute metadata. LML v2 has no declarative reference attribute (the portable materializer refuses attribute-level reference) and the Rust contract exposes reference targets only as string key passthrough. Host bridge (#228): the host.reference callback contract resolves a reference key through an installed HostBridge and refuses unhandled calls with model.type-reference.",
        aliases: &["type.reference", "reference-type"],
    },
    CapabilityEntry {
        id: "type.boolean.host-value",
        area: CapabilityArea::Model,
        title: "Boolean non-truthy/falsey cast values",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&TYPE_BOOLEAN_HOST_VALUE),
        evidence: &[
            "src/values/facets.rs",
            "src/codecs/mod.rs",
            "src/xml/moxml_binding.rs",
            "tests/scalar_parity.rs",
            "tests/values.rs",
        ],
        scope: "Ruby-host-only (#220): Boolean.cast returns values outside the truthy/falsey lexical sets unchanged (for example \"2\", 2, [] or {}) and Boolean.serialize coerces any non-nil to true; the typed Rust bool holds only true/false and the generated codecs refuse such values with this clause.",
        aliases: &["boolean-host", "type.boolean.host-value", "boolean-preserved-value"],
    },
    CapabilityEntry {
        id: "type.float.non-finite",
        area: CapabilityArea::Model,
        title: "Non-finite float values",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&TYPE_FLOAT_NON_FINITE),
        evidence: &[
            "src/values/facets.rs",
            "src/values/mod.rs",
            "src/codecs/yaml.rs",
            "src/codecs/toml.rs",
            "src/xml/moxml_binding.rs",
            "tests/scalar_parity.rs",
            "tests/values.rs",
        ],
        scope: "Ruby-host-only (#220): Ruby Float holds NaN and Infinity (YAML .nan/.inf, TOML nan/inf, XML Infinity text) and its default JSON generator refuses them; PortableFloat is finite-only and the generated YAML/TOML/XML/JSON codecs and helpers refuse non-finite floats by name instead of coercing them.",
        aliases: &["float-non-finite", "type.float.non-finite", "nan-infinity"],
    },
    CapabilityEntry {
        id: "type.float.fpconv-digit-run",
        area: CapabilityArea::Model,
        title: "Ruby json fpconv float digit-run boundary",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/values/facets.rs",
            "tests/scalar_parity.rs",
            "tests/fixtures/scalar_parity_corpus.json",
        ],
        scope: "Supported with a named digit-run boundary (#220): Ruby json 3.3.2 fpconv_dtoa emits a 17-digit digit run for a small set of binary64 values (1e23 -> 9.999999999999999e+22, 1e126 -> 9.999999999999999e+125) whose shortest round-trip spelling differs; ruby_json_float emits the shortest spelling in the same fpconv layout window (fixed for -4 < decpt <= 15 or |exp| < 10, signed exponent without padding, .0 on integral fixed values) and both spellings parse to the same binary64. The yeptris engine JSON writer documents the same host digit-run boundary.",
        aliases: &["fpconv-digit-run", "type.float.fpconv-digit-run", "float-digit-run"],
    },
    CapabilityEntry {
        id: "type.string.host-object",
        area: CapabilityArea::Model,
        title: "Arbitrary Ruby object String.cast coercion",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&TYPE_STRING_HOST_OBJECT),
        evidence: &[
            "src/values/facets.rs",
            "src/codecs/mod.rs",
            "tests/scalar_parity.rs",
            "tests/values.rs",
        ],
        scope: "Ruby-host-only (#220): neutral wire values (numbers, booleans, arrays, objects) coerce through Ruby's to_s/inspect spelling; an arbitrary Ruby user class supplies its own to_s and has no portable representation.",
        aliases: &["string-host-object", "type.string.host-object", "object-to-s"],
    },
    CapabilityEntry {
        id: "type.scalar.structured-passthrough",
        area: CapabilityArea::Model,
        title: "Ruby native scalar structured Hash pass-through",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&TYPE_SCALAR_STRUCTURED_PASSTHROUGH),
        evidence: &[
            "src/codecs/mod.rs",
            "src/values/facets.rs",
            "tests/scalar_parity.rs",
        ],
        scope: "Ruby-host-only (#220): Ruby native value types (String, Integer, Float, Symbol) keep a structured Hash document verbatim on the attribute (lutaml#1114) and output it unchanged; arrays on scalar attributes are stored as a collection value and fail validation with CollectionTrueMissingError. Typed Rust scalar fields refuse both with this clause / the scalar collection rejection.",
        aliases: &["structured-passthrough", "type.scalar.structured-passthrough", "native-structured"],
    },
    CapabilityEntry {
        id: "type.symbol.yaml-native",
        area: CapabilityArea::Model,
        title: "Native YAML Symbol scalar emission",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&TYPE_SYMBOL_YAML_NATIVE),
        evidence: &[
            "src/codecs/mod.rs",
            "src/codecs/yaml_runtime.rs.txt",
            "tests/scalar_parity.rs",
        ],
        scope: "Ruby-host-only (#220): Psych emits a Symbol object as a native :name scalar. The portable YAML codec reads Ruby :name scalars to the bare Symbol name but writes the JSON-wire :name: string spelling (quoted by the emitter), which round-trips to the same Symbol value.",
        aliases: &["symbol-yaml", "type.symbol.yaml-native", "yaml-symbol"],
    },
    CapabilityEntry {
        id: "type.hash.xml-complex",
        area: CapabilityArea::Model,
        title: "XML hash MappingHash complex shapes",
        status: CapabilityStatus::Refused,
        clause: Some(&TYPE_HASH_XML_COMPLEX),
        evidence: &[
            "src/xml/moxml_binding.rs",
            "src/xml/emitter.rs",
            "tests/scalar_parity.rs",
        ],
        scope: "Refused by name (#220): element text normalization is supported (leaf text -> string, empty element -> {}, nested elements -> objects, mixed text dropped beside elements); XML hash elements with attributes, repeated keys or a text-only root (Ruby's bare String value) refuse with this clause.",
        aliases: &["hash-xml-complex", "type.hash.xml-complex", "mapping-hash"],
    },
    CapabilityEntry {
        id: "type.hash.root-text",
        area: CapabilityArea::Model,
        title: "Root hash text-node normalization",
        status: CapabilityStatus::Refused,
        clause: Some(&TYPE_HASH_ROOT_TEXT),
        evidence: &[
            "src/values/facets.rs",
            "src/codecs/mod.rs",
            "tests/scalar_parity.rs",
        ],
        scope: "Refused by name (#220): nested objects shaped {\"text\" => string} normalize to the string like Ruby's Hash.cast; a root hash value that normalizes to a bare String cannot be held by the typed NeutralHash model and Ruby cannot serialize it back either, so the codec refuses it.",
        aliases: &["hash-root-text", "type.hash.root-text", "text-node"],
    },
    CapabilityEntry {
        id: "type.decimal.toml-emit",
        area: CapabilityArea::Model,
        title: "TOML BigDecimal emission refusal",
        status: CapabilityStatus::Refused,
        clause: Some(&TYPE_DECIMAL_TOML_EMIT),
        evidence: &[
            "src/codecs/mod.rs",
            "src/codecs/toml.rs",
            "tests/scalar_parity.rs",
        ],
        scope: "Refused by name (#220): Ruby's TOML teptris emitter has no BigDecimal serializer and raises cannot dump BigDecimal; the generated TOML codec refuses decimal output with the same message and this clause.",
        aliases: &["decimal-toml-emit", "type.decimal.toml-emit", "toml-decimal"],
    },
    CapabilityEntry {
        id: "type.integer.toml-bignum",
        area: CapabilityArea::Model,
        title: "TOML bignum emission refusal",
        status: CapabilityStatus::Refused,
        clause: Some(&TYPE_INTEGER_TOML_BIGNUM),
        evidence: &[
            "src/codecs/toml.rs",
            "tests/scalar_parity.rs",
        ],
        scope: "Refused by name (#220): Ruby's TOML teptris emitter converts Integers through signed 64-bit and raises RangeError for larger values; the generated TOML codec refuses them by name.",
        aliases: &["integer-toml-bignum", "type.integer.toml-bignum", "toml-bignum"],
    },
    CapabilityEntry {
        id: "type.value.ruby-override",
        area: CapabilityArea::Model,
        title: "Ruby custom Value subclass overrides",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&TYPE_VALUE_RUBY_OVERRIDE),
        evidence: &[
            "src/generator/named_values.rs",
            "src/generator/mod.rs",
            "src/portable/mod.rs",
            "src/contracts.rs",
            "tests/scalar_parity.rs",
            "tests/generator.rs",
            "tests/portable.rs",
        ],
        scope: "Ruby-host-only (#220): arbitrary Ruby Value subclass cast/serialize overrides and register_format_type_serializer Procs have no portable declaration. A declared base plus facets realizes a generated newtype, and a trusted TypeBinding takes precedence and supplies the Rust type (with an optional xml: codec module); a custom class without a declaration or binding refuses as MissingTypeBinding.",
        aliases: &["value-ruby-override", "type.value.ruby-override", "custom-value-override"],
    },
];

// ---- Format capability matrix -----------------------------------------------

pub static FORMAT_CAPABILITIES: &[CapabilityEntry] = &[
    CapabilityEntry {
        id: "format.xml",
        area: CapabilityArea::Format,
        title: "XML",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/plan/xml.rs",
            "src/executor/xml.rs",
            "src/lanes/leptris_lane.rs",
            "src/xml/mod.rs",
            "src/xml/moxml_binding.rs",
            "src/xml/writer_emitter.rs",
            "tests/serialization_lanes.rs",
            "tests/xml_runtime.rs",
            "tests/format_parity.rs",
            "tests/xml_options_unit.rs",
            "tests/xml_parity.rs",
            "tests/fixtures/xml_document_options/cases.json",
            "tests/fixtures/xml_parity/cases.json",
            "tests/fixtures/xml_parity/generate.rb",
            "tests/capability_parity.rs",
        ],
        scope: "XML mapping declarations, XML plan rows on both the host tree executor and the LML XML executor (including multi-spelling rows, which hydrate in spelling-group order and emit the first declared spelling like Ruby), the leptris lane behind the `leptris` feature and the moxml codegen binding behind `xml` (including hash-attribute elements as child elements); document serialization options (declaration, encoding, standalone, doctype, omit_doctype, indentation and line endings) are implemented via XmlSerializeOptions and Ruby-verified. The portable XML wire also carries raw element rules (`raw: element|content`), `map_all` raw remainders, `processing_instructions` target mappings, namespace-class `schema_location` and form-default metadata, and a JSON document-state contract (`XmlDocumentState`) that preserves parsed declaration/encoding/standalone, minimal DOCTYPE, prolog/epilog residue and root `xsi:schemaLocation` through generated `read_*_xml_with_document` / `write_*_xml_with_document` functions, verified against the Ruby fixture (tests/fixtures/xml_parity). Parsed PUBLIC/SYSTEM DOCTYPE and external entity declarations await moxml-rs non-validating external-reference parsing in a Rust 1.85-compatible release (moxml/moxml-rs#124) and refuse with clause xml.external-doctype-state; raw fragments with undeclared prefixes refuse with xml.raw-unbound-prefix, Ruby prefix/use_prefix override options refuse with xml.prefix-override, and the neutral XML plan lane refuses the new metadata with xml.plan-lane.",
        aliases: &["xml"],
    },
    CapabilityEntry {
        id: "format.json",
        area: CapabilityArea::Format,
        title: "JSON",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/plan/mod.rs",
            "src/portable/plan.rs",
            "src/lanes/yeptris_lane.rs",
            "src/codecs/mod.rs",
            "src/codecs/runtime.rs.txt",
            "src/json_options.rs",
            "src/value.rs",
            "src/bin/json-option-bench.rs",
            "tests/json.rs",
            "tests/json_generator_options.rs",
            "tests/portable.rs",
            "tests/parity.rs",
            "tests/json_parser_options.rs",
            "tests/calendar_json_options.rs",
            "tests/fixtures/json_generator_options/cases.json",
            "tests/fixtures/json_parser_options/cases.json",
            "tests/fixtures/calendar_json_options/cases.json",
            "tests/capability_parity.rs",
        ],
        scope: "JSON mapping declarations, key-value plan rows, generated JSON codecs, the yeptris lane behind the `yaml` feature and Ruby-compatible JSON options via json_options. With the `yaml` feature, generator options ride yeptris 0.6.131 json::GenerateOptions and the serde parser surface rides json::ParseOptions; the host writer/parser remains for builds without the engine and for engine-uncovered corners (derived rfc8785, sort_keys/depth translation, exact lexical neutral values and integers wider than 64 bits). Calendar types under generator options are Ruby-byte-verified (tests/fixtures/calendar_json_options); JsonParserOptions covers allow_duplicate_key, allow_nan and max_nesting (default 100) with generated read_*_json_with_options entry points matching Ruby JSON.parse 3.3 and Ruby LutaML's forwarded max_nesting (tests/fixtures/json_parser_options). Executable as_json/sort_keys Procs are ruby-host-only; serde_json values cannot hold non-finite numbers (the neutral parser keeps Ruby's NaN/Infinity/-Infinity spellings). Benchmarks: src/bin/json-option-bench.rs.",
        aliases: &["json"],
    },
    CapabilityEntry {
        id: "format.yaml",
        area: CapabilityArea::Format,
        title: "YAML",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lanes/yeptris_lane.rs",
            "src/lml/tree.rs",
            "src/registry/mod.rs",
            "src/portable/plan.rs",
            "src/codecs/yaml.rs",
            "src/codecs/yaml_runtime.rs.txt",
            "src/yaml_options.rs",
            "tests/lml.rs",
            "tests/registry.rs",
            "tests/portable.rs",
            "tests/format_parity.rs",
            "tests/format_options.rs",
            "tests/yaml.rs",
            "tests/yaml_emit_options.rs",
            "tests/fixtures/format_options/cases.json",
            "tests/fixtures/yaml_emit_options/cases.json",
            "tests/fixtures/yaml_emit_options/generate.rb",
        ],
        scope: "YAML plan rows, the yeptris lane behind the `yaml` feature with Psych-compatible YAML 1.1 scalar resolution and Psych block-emitter bytes, raw YAML tree loading for LML and registry parsing; multi-document streams are supported by format.yamls. Ruby standard-adapter Psych representation options (indentation, line_width, canonical, header) are wired through yaml_options::YamlSerializeOptions: the Psych default layout uses the Psych-compatible block emitter, non-default indentation and line_width parse the Psych-styled document and re-emit it through yeptris EmitOptions (explicit_document_start(true) plus indent/line_width/LineWidth), and header prefixes the `%YAML 1.1` directive (yeptris has no version-directive option). canonical (Psych's libyaml canonical form differs from yeptris's fixed flow canonical form), line_width folded-block strings (any key or value longer than the width, where Psych selects its folded scalar style) and chomped explicit literal indentation indicators (Psych writes `|2-`, yeptris writes `|-2`) refuse with the named format.yaml.representation-options clause. Ruby-byte parity across the option matrix is recorded in tests/fixtures/yaml_emit_options and replayed by tests/yaml_emit_options.rs and the generated write_*_yaml_with_options entry point in tests/yaml.rs; host-local timestamp casting (Ruby host timezone; Rust canonicalizes naive timestamps as UTC) and non-finite float fields (.inf/-.inf/.nan versus the finite portable float contract; generated codecs and helpers refuse them with clause type.float.non-finite) are recorded boundaries in tests/fixtures/format_options.",
        aliases: &["yaml", "yml"],
    },
    CapabilityEntry {
        id: "format.toml",
        area: CapabilityArea::Format,
        title: "TOML",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lanes/toml_lane.rs",
            "src/lanes/engine.rs",
            "src/codecs/toml.rs",
            "src/lml/executable/toml.rs",
            "src/registry/mod.rs",
            "tests/toml.rs",
            "tests/portable.rs",
            "tests/format_parity.rs",
            "tests/format_options.rs",
            "tests/fixtures/format_options/cases.json",
        ],
        scope: "TOML mapping rows, generated codecs and the teptris lane behind the `toml` feature with Ruby-style double-quoted strings, comment round-trip (dropped, like toml_rb), and an explicit datetime policy: native datetimes require a lexical binding on a datetime-typed field and refuse otherwise (Ruby casts them to Time/DateTime). TOML's no-null contract keeps null-valued shapes refused; Ruby teptris/tomlib/toml_rb adapter selection is probed through engine_probe and replaced by compile-time Cargo features (format.engine-selection), and Ruby TOML adapters accept and ignore option arguments (tests/fixtures/format_options). Non-finite floats and BigDecimal/bignum outputs refuse with clauses type.float.non-finite, type.decimal.toml-emit and type.integer.toml-bignum.",
        aliases: &["toml"],
    },
    CapabilityEntry {
        id: "format.hash",
        area: CapabilityArea::Format,
        title: "Hash",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/plan/mod.rs",
            "src/lanes/mod.rs",
            "src/portable/plan.rs",
            "src/portable/bindings.rs",
            "src/lml/validate/mod.rs",
            "tests/parity.rs",
            "tests/xml_kv_parity.rs",
            "tests/format_parity.rs",
            "tests/serialization_lanes.rs",
            "tests/derived_mappings.rs",
            "tests/capability_parity.rs",
            "tests/fixtures/derived_mappings/cases.json",
        ],
        scope: "The host key-value lane executes Hash plans (aliases, child/root mappings, render policies, static value maps) and generated Hash readers/writers use the declared mappings.hash mapping when present, otherwise reuse the JSON mapping (default attribute mapping when no json mapping exists). The Rust LML v2 wire accepts the separate mappings.hash spelling and Hash profiles fill it; Ruby runtime hsh mapping parse/emit parity is recorded in tests/fixtures/derived_mappings. Ruby's LML v2 exporter still refuses divergent derived mappings and collapses identical twins; Ruby's json-only Hash default is recorded in tests/fixtures/format_parity/cases.json, and Ruby Hash adapters ignore options (tests/fixtures/format_options).",
        aliases: &["hash"],
    },
    CapabilityEntry {
        id: "format.key-value",
        area: CapabilityArea::Format,
        title: "Shared key-value infrastructure",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/contracts.rs",
            "src/portable/plan.rs",
            "src/lanes/mod.rs",
            "tests/portable.rs",
            "tests/xml_kv_parity.rs",
            "tests/format_parity.rs",
            "tests/derived_mappings.rs",
            "tests/plan_executor.rs",
            "tests/fixtures/derived_mappings/cases.json",
        ],
        scope: "Shared key aliases, render policies, child/root mappings, static value-map transformations and plan refusal gates serve JSON, YAML, YAMLS, JSONL, TOML and Hash. Separate derived mapping spelling (mappings.hash/jsonl/yamls) is accepted by the Rust wire and honored by plans, stream lanes, generated codecs and profiles. Ruby-host-only: custom serialization methods (kv.custom_method), runtime value-map overrides (kv.runtime_value_map_override) and bespoke keyed child-map/RootMap collection callbacks (model.custom-collection).",
        aliases: &["key-value", "key_value", "keyvalue", "kv"],
    },
    CapabilityEntry {
        id: "format.lml",
        area: CapabilityArea::Format,
        title: "LML declarations and document graph",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lml/mod.rs",
            "src/lml/validate/mod.rs",
            "src/lml/executor.rs",
            "src/lml/model_schema.rs",
            "src/portable/mod.rs",
            "src/registry/mod.rs",
            "tests/lml.rs",
            "tests/lml_pipeline.rs",
            "tests/lml_executor.rs",
            "tests/model_schema_lowering.rs",
            "tests/portable.rs",
        ],
        scope: "Neutral portable-exact JSON/YAML declarations, validation, canonical identity, the executable LML document graph/parser, instance executor (CSV/XML imports and exports, collection validation), external model_schema.json lowering and registry parsing.",
        aliases: &["lml", "lutaml"],
    },
    CapabilityEntry {
        id: "format.jsonl",
        area: CapabilityArea::Format,
        title: "JSON Lines stream",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/plan/mod.rs",
            "src/lanes/mod.rs",
            "src/codecs/mod.rs",
            "src/contracts.rs",
            "src/portable/plan.rs",
            "tests/format_parity.rs",
            "tests/parity.rs",
            "tests/derived_mappings.rs",
            "tests/fixtures/derived_mappings/cases.json",
        ],
        scope: "Generated JSONL codecs and the JSONL stream plan format/lane read blank-line-skipping compact records with malformed-line reporting and write newline-joined compact records. The Rust LML v2 wire accepts the separate mappings.jsonl spelling; plans, stream lanes, generated codecs and JSONL profiles honor it symmetrically. Ruby's JSONL parse honors the declared jsonl mapping while Ruby's baseline to_jsonl emit still uses the JSON twin mapping (recorded in tests/fixtures/derived_mappings), and Ruby's LML v2 exporter refuses/collapses derived mappings.",
        aliases: &["jsonl", "json-lines", "json-lines-stream", "jsonl-stream"],
    },
    CapabilityEntry {
        id: "format.yamls",
        area: CapabilityArea::Format,
        title: "YAML stream",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/plan/mod.rs",
            "src/lanes/mod.rs",
            "src/codecs/yaml.rs",
            "src/codecs/yaml_runtime.rs.txt",
            "src/contracts.rs",
            "src/portable/plan.rs",
            "tests/format_parity.rs",
            "tests/parity.rs",
            "tests/derived_mappings.rs",
            "tests/fixtures/derived_mappings/cases.json",
        ],
        scope: "Generated YAMLS codecs and the YAMLS stream plan format/lane read multi-document streams with null-document skipping, aliases, merge keys, YAML 1.1 scalar resolution, invalid-document split fallback and Psych-byte emission. The Rust LML v2 wire accepts the separate mappings.yamls spelling; plans, stream lanes, generated codecs and YAMLS profiles honor it symmetrically. Ruby's from_yamls parse honors the declared yamls mapping while Ruby's baseline as_yamls/to_yamls emit uses the YAML twin mapping (recorded in tests/fixtures/derived_mappings), and Ruby's LML v2 exporter refuses/collapses derived mappings; local-timezone timestamps remain a host boundary.",
        aliases: &["yamls", "yaml-stream", "yaml-streams"],
    },
    CapabilityEntry {
        id: "format.jsonld",
        area: CapabilityArea::Format,
        title: "JSON-LD",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/rdf/mod.rs",
            "src/jsonld/mod.rs",
            "src/lml/validate/mapping.rs",
            "src/codecs/rdf.rs",
            "tests/rdf_parity.rs",
            "tests/rdf_wire.rs",
            "tests/rdf_codecs.rs",
            "tests/fixtures/rdf_parity/cases.json",
        ],
        scope: "Portable JSON-LD adapter, RDF namespaces/literals, explicit context term transforms and linked-data transform (@id, @type, predicates, @graph members, keyword stripping, language maps, URI references) verified against Ruby fixtures and the Ruby-generated c3 parity corpus; compact and pretty JSON-LD bytes match Ruby's generator, and JsonGeneratorOptions covers the Ruby generator option set. LML v2 carries the declaration under mappings.rdf (projected by the Ruby exporter and reconstructed by the Ruby importer), and generated Rust codecs read/write JSON-LD. Ruby subject/link Procs map to {attribute} templates or named trusted host bindings (format.rdf.host-binding); JSON adapter engine selection is host-only, matching the json row.",
        aliases: &["jsonld", "json-ld", "json_ld"],
    },
    CapabilityEntry {
        id: "format.yamlld",
        area: CapabilityArea::Format,
        title: "YAML-LD",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/rdf/mod.rs",
            "src/yamlld/mod.rs",
            "src/lml/validate/mapping.rs",
            "src/codecs/rdf.rs",
            "tests/rdf_parity.rs",
            "tests/rdf_wire.rs",
            "tests/rdf_codecs.rs",
            "tests/yaml_emit_options.rs",
            "tests/fixtures/rdf_parity/cases.json",
            "tests/fixtures/yaml_emit_options/cases.json",
            "tests/fixtures/yaml_emit_options/generate.rb",
        ],
        scope: "Portable YAML-LD adapter over strict YAML safe loading (disallowed tags/anchors and malformed YAML refused) and the shared linked-data transform, with Ruby-matched fixtures and Ruby-generated c3 parity corpus cases. With the yaml feature the Psych-compatible block emitter reproduces Ruby's YAML-LD bytes; generator-only builds fall back to serde_yaml with the same data model. YamlLdOptions aliases yaml_options::YamlSerializeOptions: indentation, line_width and header re-emit the Psych-styled document through yeptris EmitOptions and header adds the `%YAML 1.1` directive, with Ruby-byte fixtures in tests/fixtures/yaml_emit_options (yamlld cases) and rdf_parity indentation4; canonical, folded-block line_width and chomped explicit literal indentation indicators refuse with the named format.yamlld.representation-options clause, and non-default options in generator-only builds also refuse with that clause because they need the yaml feature. LML v2 carries the declaration under mappings.rdf (Ruby exporter projection and importer reconstruction included) and generated Rust codecs read/write YAML-LD.",
        aliases: &["yamlld", "yaml-ld", "yaml_ld"],
    },
    CapabilityEntry {
        id: "format.rdf",
        area: CapabilityArea::Format,
        title: "RDF",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/rdf/mod.rs",
            "src/lml/validate/mapping.rs",
            "src/codecs/rdf.rs",
            "tests/rdf_parity.rs",
            "tests/rdf_wire.rs",
            "tests/rdf_codecs.rs",
            "tests/fixtures/rdf_parity/cases.json",
        ],
        scope: "Portable RDF namespaces/namespace sets, IRIs, literals (language/datatype tags and Turtle/JSON-LD terms), Context/TermDefinition transforms, predicate/member rules, subject templates and trusted host bindings, declared once in LML v2 mappings.rdf, projected by the Ruby LML v2 exporter and reconstructed by the Ruby importer, and verified against Ruby fixtures and the Ruby-generated c3 parity corpus. The Ruby class-bound rdf DSL and executable subject/link Procs remain host-side: declarative {attribute} subject templates and string links project, wire declarations name templates or trusted bindings, and malformed Proc declarations refuse with format.rdf.host-binding. Explicit context declarations are an optional wire extension that Ruby import refuses by name.",
        aliases: &["rdf"],
    },
    CapabilityEntry {
        id: "format.turtle",
        area: CapabilityArea::Format,
        title: "Turtle",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/rdf/mod.rs",
            "src/turtle/mod.rs",
            "src/lml/validate/mapping.rs",
            "src/codecs/rdf.rs",
            "tests/rdf_parity.rs",
            "tests/rdf_wire.rs",
            "tests/rdf_codecs.rs",
            "tests/fixtures/rdf_parity/cases.json",
        ],
        scope: "Portable Turtle parser/writer and RDF graph serialization/deserialization over the RDF mapping (prefixes, compact names, blank nodes/property lists, literals with language/datatype tags, numbers/booleans including canonical xsd:double, member links and missing-subject refusals), Ruby-verified by byte-identical writer output, graph equivalence and attribute round trips against fixtures and the Ruby-generated c3 parity corpus. Ruby adapter parse/write options are ignored in Ruby itself and no options are accepted here. Declarations live in LML v2 mappings.rdf (Ruby exporter projection and importer reconstruction included) and generated Rust codecs read/write Turtle.",
        aliases: &["turtle", "ttl"],
    },
    CapabilityEntry {
        id: "format.vformat",
        area: CapabilityArea::Format,
        title: "VFormat",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/vobject/mod.rs",
            "src/vformat/mod.rs",
            "src/vcard/mod.rs",
            "tests/content_lines_parity.rs",
            "tests/fixtures/content_lines_parity/cases.json",
        ],
        scope: "Portable vObject content-line tokenizer/serializer and VFormat codec (RFC 6868 parameters, text/list escaping, structured fields, 75-octet folding, source-byte preservation, standalone properties and edit invalidation) with Ruby-generated fixtures, including golden vObject byte round trips. The Ruby `vformat do` mapping DSL, Transform and Adapter register lml_export: false and stay host-side (clause vformat.mapping-dsl); typed vCard models cover the shipped mappings.",
        aliases: &["vformat", "v-format"],
    },
    CapabilityEntry {
        id: "format.custom-adapter",
        area: CapabilityArea::Format,
        title: "Custom adapters",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/registry/mod.rs",
            "src/contracts.rs",
            "src/xml/contract.rs",
            "tests/adapters_parity.rs",
        ],
        scope: "Portable CustomAdapter trait bound to FormatKind::Custom registry declarations for parse and emit, alongside grammar-lens declarations; AdapterCapabilityProbe (Registry::adapter_probe / adapter_capabilities) reports bound/unbound state and an unbound custom declaration refuses with the inherited format.custom-adapter clause marker. Ruby runtime adapter-class registration is ruby-host-only (format.custom-adapter.ruby-host).",
        aliases: &["custom-adapter", "custom-adapters", "custom_adapter", "adapter-extension"],
    },
    CapabilityEntry {
        id: "format.custom-adapter.ruby-host",
        area: CapabilityArea::Format,
        title: "Ruby host adapter classes",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&FORMAT_CUSTOM_ADAPTER_RUBY_HOST),
        evidence: &[
            "src/registry/mod.rs",
            "tests/adapters_parity.rs",
        ],
        scope: "Ruby runtime adapter-class registration (register_adapter_class) and arbitrary Ruby format classes execute Ruby code and have no portable declaration; a compiled Rust consumer binds a CustomAdapter to a FormatKind::Custom declaration instead. The native probe reports bound/unbound state and the unbound declaration refuses with format.custom-adapter.",
        aliases: &[
            "adapter.ruby-host",
            "custom-adapter.ruby-host",
            "ruby-adapter-classes",
        ],
    },
    CapabilityEntry {
        id: "format.serialization-profile",
        area: CapabilityArea::Format,
        title: "Serialization profiles",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/portable/profiles.rs",
            "tests/profiles.rs",
        ],
        scope: "Rust-native named mapping profiles (declare/resolve/remove/list, per-format selection, Ruby UnknownMappingError message including the hsh DSL name, base-mapping isolation and root-only plan substitution keeping child base mappings, plan compilation for JSON, YAML, TOML, XML, Hash, JSONL and YAMLS) over portable bundles. Ruby LML v2 does not export named profiles; Ruby DSL declarations, runtime mapping objects and per-call selection on Ruby objects are ruby-host-only, so the row awaits a Ruby exporter profile projection.",
        aliases: &[
            "serialization-profile",
            "serialization-profiles",
            "serialization_profile",
            "mapping-profile",
            "profiles",
        ],
    },
    CapabilityEntry {
        id: "format.json.generator-options",
        area: CapabilityArea::Format,
        title: "JSON generator options",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/json_options.rs",
            "src/value.rs",
            "src/codecs/mod.rs",
            "src/codecs/runtime.rs.txt",
            "src/bin/json-option-bench.rs",
            "tests/json_generator_options.rs",
            "tests/json.rs",
            "tests/json_parser_options.rs",
            "tests/calendar_json_options.rs",
            "tests/fixtures/json_generator_options/cases.json",
            "tests/fixtures/json_generator_options/generate.rb",
            "tests/fixtures/json_parser_options/cases.json",
            "tests/fixtures/json_parser_options/generate.rb",
            "tests/fixtures/calendar_json_options/cases.json",
        ],
        scope: "Ruby JSON generator options: pretty, indent, space, space_before, object_nl, array_nl, sort_keys, ascii_only, script_safe with the escape_slash alias, allow_nan, allow_duplicate_key, as_json, buffer_initial_length, depth, max_nesting, strict and derived rfc8785, byte-verified against Ruby's json 3.3.2 generator through tests/fixtures/json_generator_options. Generation rides yeptris 0.6.131 json::GenerateOptions when the `yaml` feature links the engine, with the host writer for engine-free builds and uncovered corners (derived rfc8785 and integers wider than 64 bits); LutaML translates sort_keys and depth around the engine. Calendar types under the option matrix are Ruby-byte-verified through tests/fixtures/calendar_json_options. The parser options allow_duplicate_key, allow_nan and max_nesting are implemented as JsonParserOptions/filter_parser_options (yeptris json::ParseOptions on the serde surface under `yaml`; the exact neutral parser keeps lexical number spellings) and generated read_*_json_with_options entry points against Ruby JSON.parse 3.3 (tests/fixtures/json_parser_options); Ruby LutaML's adapter forwards only max_nesting, so its duplicate rejection matches the Rust default. Executable as_json/sort_keys Procs are ruby-host-only (truthy as_json refuses with Ruby's TypeError message); allow_nan has no effect on serde_json generator values because serde_json cannot hold non-finite numbers, while the parser's neutral surface carries NaN/Infinity/-Infinity spellings. Benchmarks: src/bin/json-option-bench.rs.",
        aliases: &[
            "json.generator-options",
            "json-generator-options",
            "generator-options",
        ],
    },
    CapabilityEntry {
        id: "format.xml.document-options",
        area: CapabilityArea::Format,
        title: "XML document options",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/xml/moxml_binding.rs",
            "src/xml/writer_emitter.rs",
            "src/xml/reader_emitter.rs",
            "tests/xml_runtime.rs",
            "tests/xml_options_unit.rs",
            "tests/xml_parity.rs",
            "tests/fixtures/xml_document_options/cases.json",
            "tests/fixtures/xml_parity/cases.json",
            "tests/fixtures/xml_parity/generate.rb",
        ],
        scope: "Ruby to_xml document options implemented and Ruby byte-verified via XmlSerializeOptions and generated write_*_xml_with_options: declaration true/false/version/preserve, encoding (including declaration forcing), standalone yes/no/text/preserve, doctype name/public/system, omit_doctype, indentation including compact 0 and line endings on the declaration/doctype/document-residue path. Parsed document state round-trips through the XmlDocumentState contract and the generated read_*_xml_with_document / write_*_xml_with_document functions: declaration version/encoding/standalone, minimal DOCTYPE (Ruby's extractor ignores internal subsets), prolog/epilog comments and processing instructions in source order (epilog emission follows Ruby's builder ordering), and root xsi:schemaLocation; the parsed DOCTYPE wins over the doctype option as in Ruby. Remaining boundaries: PUBLIC/SYSTEM DOCTYPE and external entity declarations await moxml-rs external-reference parsing compatible with the Rust 1.85 floor (clause xml.external-doctype-state), Ruby's prefix/use_prefix default-namespace override heuristics refuse with clause xml.prefix-override, and non-UTF-8 output byte transcoding is not performed (declaration labels and UTF-8 string content only).",
        aliases: &[
            "xml.document-options",
            "xml-document-options",
            "document-options",
        ],
    },
    CapabilityEntry {
        id: "format.engine-selection",
        area: CapabilityArea::Format,
        title: "Adapter engine selection",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lanes/engine.rs",
            "tests/adapters_parity.rs",
        ],
        scope: "Explicit request-time engine selection maps Ruby adapter names (JSON/JSONL standard/standard_json/multi_json/oj/yeptris, YAML/YAMLS standard/standard_yaml/yeptris, TOML teptris/tomlib/toml_rb, XML moxml/leptris/nokogiri/rexml, Hash standard/standard_hash) onto compiled lanes or host codecs, returning named Unavailable selections for Ruby-gem-only or uncompiled engines and Ruby-shaped UnknownAdapterType errors for unknown names. engine_probe/engine_probes report each name's kind, compiled availability, selection and refusal clause, and JSONL/YAMLS specs agree with selection; selection never reads environment variables or config files. Ruby adapter classes themselves are ruby-host-only (format.engine-selection.ruby-engine).",
        aliases: &[
            "adapters.engine-selection",
            "engine-selection",
            "adapter-engine-selection",
        ],
    },
    CapabilityEntry {
        id: "format.engine-selection.ruby-engine",
        area: CapabilityArea::Format,
        title: "Ruby host adapter engines",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&FORMAT_ENGINE_SELECTION_RUBY_ENGINE),
        evidence: &[
            "src/lanes/engine.rs",
            "tests/adapters_parity.rs",
        ],
        scope: "Ruby-gem adapter engines (oj, multi_json, tomlib, toml_rb, nokogiri, rexml) run Ruby gems in the Ruby process and cannot run inside Rust; explicit selection returns a named Unavailable selection and the probe attaches this refusal clause.",
        aliases: &[
            "adapters.engine-selection.ruby-engine",
            "engine-selection.ruby-engine",
            "ruby-adapter-engines",
        ],
    },
    CapabilityEntry {
        id: "format.vcard",
        area: CapabilityArea::Format,
        title: "vCard",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/vcard/mod.rs",
            "src/vobject/mod.rs",
            "tests/content_lines_parity.rs",
            "tests/fixtures/content_lines_parity/cases.json",
        ],
        scope: "Portable vCard 3.0/4.0 models (Card, Property, Name, Organization, Address) with from_vobject/to_vobject over the vObject codec, structured fields, parameter preservation, scalar metadata, multiple cards and Ruby-verified golden fixtures including the vCard spec cases. Ruby vCard classes and the vobject DSL mapping registration are host-side model definitions (clause vcard.host-classes).",
        aliases: &["vcard"],
    },
    CapabilityEntry {
        id: "format.vobject",
        area: CapabilityArea::Format,
        title: "vObject",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/vobject/mod.rs",
            "tests/content_lines_parity.rs",
            "tests/fixtures/content_lines_parity/cases.json",
        ],
        scope: "Portable vObject parser/serializer (line unfolding, grouped properties, quoted parameters, nested components in document order, 75-octet folding, escape-preserving text values and Ruby-matching error messages) with Ruby-generated fixtures and golden byte round trips. The Ruby vobject DSL mapping compiler is host-side (clause vobject.mapping-dsl); the shipped vCard mappings are implemented as typed models.",
        aliases: &["vobject"],
    },
];

/// Execution feature entries for the supported formats.
pub static EXECUTION_CAPABILITIES: &[CapabilityEntry] = &[
    CapabilityEntry {
        id: "execution.plan-wire",
        area: CapabilityArea::Execution,
        title: "Compiled plan wire and executor",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/plan/mod.rs",
            "src/executor/mod.rs",
            "src/executor/hydrate.rs",
            "src/executor/emit.rs",
            "tests/plan_executor.rs",
        ],
        scope: "Versioned plan graphs compile atomically and hydrate/emit through the explicit frame-stack executor with refusal gates.",
        aliases: &["plan-wire", "execution.plan-wire", "executor"],
    },
    CapabilityEntry {
        id: "execution.lanes",
        area: CapabilityArea::Execution,
        title: "Explicit serialization lanes",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/lanes/mod.rs",
            "src/lanes/leptris_lane.rs",
            "src/lanes/yeptris_lane.rs",
            "src/lanes/toml_lane.rs",
            "tests/serialization_lanes.rs",
        ],
        scope: "Each format resolves to one explicit lane family (leptris/yeptris/teptris/host), probed by compiled capabilities and never environment-driven.",
        aliases: &["lanes", "lane-family"],
    },
    CapabilityEntry {
        id: "execution.generated-codecs",
        area: CapabilityArea::Execution,
        title: "Generated Rust codecs",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/generator/mod.rs",
            "src/codecs/mod.rs",
            "src/xml/mod.rs",
            "tests/generator.rs",
            "tests/json.rs",
            "tests/xml_runtime.rs",
        ],
        scope: "Model, JSON and XML emitters generate deterministic Rust types, codecs and validation hooks from the same bundle identity.",
        aliases: &["generated-codecs", "codecs", "generation"],
    },
    CapabilityEntry {
        id: "execution.streaming",
        area: CapabilityArea::Execution,
        title: "Bounded-memory streaming",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/stream/mod.rs",
            "src/stream/jsonl.rs",
            "src/stream/yamls.rs",
            "src/stream/xml.rs",
            "src/xml/engine.rs",
            "src/bin/stream-report.rs",
            "tests/streaming.rs",
            "tests/streaming_memory_xml.rs",
            "docs/streaming.adoc",
        ],
        scope: "Record-at-a-time plan execution with explicit record/byte/time bounds, cooperative cancellation, pull backpressure and per-record complement preservation: JSONL streams incrementally from any BufRead; YAMLS streams document-at-a-time over the yeptris stream iterator (slice-based); XML streams repeated record elements incrementally through the safe leptris-rs SaxParser chunk-feed API from any Read and emits standalone record documents through the safe XmlWriter streaming sink (leptris 1.10.41+), with pull (RecordStream) and push readers, inherited namespace resolution, text/CDATA/comment/PI preservation, UTF-8 reassembly, bounded chunk-plus-record memory, a plan-free XML event stream (XmlEventReader/visit_xml_events/XmlEventStats) and per-run XmlStreamMetrics/XmlWriteMetrics hooks for host profilers. Single-document formats and wrapper-framed XML emission refuse with named clauses.",
        aliases: &["streaming", "bounded-streaming", "stream", "record-stream"],
    },
    CapabilityEntry {
        id: "stream.full-tree-required",
        area: CapabilityArea::Execution,
        title: "Whole-tree shapes (streaming refusal)",
        status: CapabilityStatus::Refused,
        clause: Some(&STREAM_FULL_TREE_REQUIRED),
        evidence: &["src/stream/mod.rs", "tests/streaming.rs", "docs/streaming.adoc"],
        scope: "Refused by name: single-document json/yaml/toml/hash plans and xml plans without a declared record element have no streaming record boundary. Use the batch lane.",
        aliases: &["full-tree-required"],
    },
    CapabilityEntry {
        id: "stream.lane-unavailable",
        area: CapabilityArea::Execution,
        title: "Streaming lane not compiled",
        status: CapabilityStatus::Refused,
        clause: Some(&STREAM_LANE_UNAVAILABLE),
        evidence: &["src/stream/mod.rs", "src/portable/wasm.rs", "tests/streaming.rs"],
        scope: "Refused by name only when the format's streaming lane is not compiled into the build: YAMLS without the yaml feature, and XML on WebAssembly builds (native builds link the moxml-backed XML engine in the default and runtime feature sets, so XML streaming is advertised there). The WASM surface reports the same refusal.",
        aliases: &["lane-unavailable"],
    },
    CapabilityEntry {
        id: "stream.xml.unsupported-root-content",
        area: CapabilityArea::Execution,
        title: "XML root content outside record elements",
        status: CapabilityStatus::Refused,
        clause: Some(&STREAM_XML_UNSUPPORTED_ROOT_CONTENT),
        evidence: &["src/stream/xml.rs", "tests/streaming.rs", "docs/streaming.adoc"],
        scope: "Refused by name: root attributes, mixed root text and non-record root sibling elements have no per-record representation; nested record paths and wrapper-level content require the batch full-tree lane.",
        aliases: &["unsupported-root-content"],
    },
    CapabilityEntry {
        id: "stream.xml.wrapper-emit",
        area: CapabilityArea::Execution,
        title: "Wrapper-framed XML stream emission",
        status: CapabilityStatus::Refused,
        clause: Some(&STREAM_XML_WRAPPER_EMIT),
        evidence: &["src/stream/xml.rs", "src/xml/engine.rs", "tests/streaming.rs", "docs/streaming.adoc"],
        scope: "Refused by name: wrapper composition is not implemented by the streaming record writer. Records emit as standalone XML documents through the engine XmlWriter streaming sink (with declaration/indent/empty-form options) or through the batch lane.",
        aliases: &["wrapper-emit"],
    },
];

/// Library feature entries for path, store, content-line models and Liquid
/// boundaries (issue #226). Supported rows carry the portable implementation
/// and its evidence; `ruby-host-only` rows carry the stable clause that names
/// the host boundary.
pub static LIBRARY_CAPABILITIES: &[CapabilityEntry] = &[
    CapabilityEntry {
        id: "path.expression",
        area: CapabilityArea::Library,
        title: "Path expression grammar and resolution",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/graph/query.rs",
            "tests/edit_path_patch.rs",
            "tests/graph_bindings.rs",
        ],
        scope: "Lutaml::Path parser, condition AST and evaluator, globs, charsets, brace alternation, deep wildcards and neutral/instance-graph resolution.",
        aliases: &["path-expression", "path-query"],
    },
    CapabilityEntry {
        id: "path.lens",
        area: CapabilityArea::Library,
        title: "Path Lens and View over neutral values",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/graph/lens.rs",
            "tests/neutral_path_lens.rs",
            "tests/fixtures/path_lens_parity/cases.json",
        ],
        scope: "Ruby Lutaml::Path::Lens/View get/put/delete/insert/append/merge and subviews with concrete missing-final-key and array-append targets, dynamic single-address matching and Ruby-matched error kinds over neutral Value objects/arrays; Ruby-generated fixture replay.",
        aliases: &["path-lens", "path-view"],
    },
    CapabilityEntry {
        id: "path.patch",
        area: CapabilityArea::Library,
        title: "Path Patch wire, composition and diff",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/edit/patch.rs",
            "tests/edit_path_patch.rs",
        ],
        scope: "Ruby Lutaml::Path::Patch version-1 JSON wire with tagged values, from_entries, compose, apply and structural diff over neutral values.",
        aliases: &["path-patch"],
    },
    CapabilityEntry {
        id: "path.model-extension",
        area: CapabilityArea::Library,
        title: "Serializable model.at extension",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&PATH_MODEL_EXTENSION),
        evidence: &["src/graph/lens.rs", "src/graph/query.rs"],
        scope: "Ruby-host-only: Lutaml::Path::ModelExtensions#at and Lens/View attribute reads and writes over live Lutaml::Serializable instances, plus ComparableModel StructuralDiff model-valued patch entries rehydrated by the host. The portable PathLens/PathView cover the same rules over neutral Value documents.",
        aliases: &["model-extension", "serializable-at"],
    },
    CapabilityEntry {
        id: "store.protocol",
        area: CapabilityArea::Library,
        title: "Store protocol digest, journal and revisions",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/store/protocol.rs",
            "tests/store_parity.rs",
            "tests/store_oracle.rs",
            "tests/fixtures/store_parity/cases.json",
            "docs/parity/store.adoc",
        ],
        scope: "Canonical digest, NDJSON journal wire, revision stamps, conditional operations, tombstones, generations and replay.",
        aliases: &["store-protocol"],
    },
    CapabilityEntry {
        id: "store.integrity",
        area: CapabilityArea::Library,
        title: "Store integrity metadata and repair",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/store/integrity.rs",
            "tests/store_parity.rs",
            "tests/store_oracle.rs",
            "tests/fixtures/store_parity/cases.json",
            "docs/parity/store.adoc",
        ],
        scope: "Checksums (sha256/sha512/sha1/md5), integrity metadata verification and corruption repair.",
        aliases: &["store-integrity"],
    },
    CapabilityEntry {
        id: "store.manifest",
        area: CapabilityArea::Library,
        title: "Store manifest enumeration",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &["src/store/manifest.rs", "tests/store_parity.rs", "docs/parity/store.adoc"],
        scope: "Manifest parse/build/JSON/YAML, key lookup and entry digest matching.",
        aliases: &["store-manifest"],
    },
    CapabilityEntry {
        id: "store.registry",
        area: CapabilityArea::Library,
        title: "Store storage keys and model registry",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/store/registry.rs",
            "tests/store_parity.rs",
            "tests/store_oracle.rs",
            "tests/fixtures/store_parity/cases.json",
            "docs/parity/store.adoc",
        ],
        scope: "StorageKey splitting, registration metadata, neutral-record key and polymorphic extraction and exact-name lookup.",
        aliases: &["store-registry", "store-storage-key"],
    },
    CapabilityEntry {
        id: "store.predicate-query",
        area: CapabilityArea::Library,
        title: "Store predicates and queries",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/store/predicate.rs",
            "src/store/query.rs",
            "tests/store_parity.rs",
            "tests/store_oracle.rs",
            "tests/fixtures/store_parity/cases.json",
            "docs/parity/store.adoc",
        ],
        scope: "Ruby Predicate matching/building and lazy chainable Query filtering, ordering, pagination and aggregation over neutral records.",
        aliases: &["store-predicate", "store-query"],
    },
    CapabilityEntry {
        id: "store.memory-adapter",
        area: CapabilityArea::Library,
        title: "Store memory adapter, cache and BasicStore",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/store/adapter.rs",
            "src/store/cache.rs",
            "src/store/basic_store.rs",
            "tests/store_parity.rs",
            "docs/parity/store.adoc",
        ],
        scope: "In-memory adapter with bounds/TTL/bulk operations, LRU cache with TTL and read-through BasicStore with model-scoped query execution.",
        aliases: &["store-memory-adapter", "store-cache", "store-basic-store"],
    },
    CapabilityEntry {
        id: "store.adapter.filesystem",
        area: CapabilityArea::Library,
        title: "Store filesystem adapter",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&STORE_ADAPTER_FILESYSTEM),
        evidence: &["src/store/mod.rs", "docs/parity/store.adoc"],
        scope: "Ruby-host-only transport: host flock/locking and percent-encoded host paths.",
        aliases: &["store-filesystem"],
    },
    CapabilityEntry {
        id: "store.adapter.sqlite",
        area: CapabilityArea::Library,
        title: "Store SQLite adapter",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&STORE_ADAPTER_SQLITE),
        evidence: &["src/store/mod.rs", "docs/parity/store.adoc"],
        scope: "Ruby-host-only transport: binds the host sqlite3 driver.",
        aliases: &["store-sqlite"],
    },
    CapabilityEntry {
        id: "store.database_store",
        area: CapabilityArea::Library,
        title: "Store DatabaseStore",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&STORE_DATABASE_STORE),
        evidence: &["src/store/mod.rs", "docs/parity/store.adoc"],
        scope: "Ruby-host-only: DatabaseStore materializes Ruby Serializable classes and polymorphic constants.",
        aliases: &["store-database"],
    },
    CapabilityEntry {
        id: "store.package_store",
        area: CapabilityArea::Library,
        title: "Store PackageStore and package transports",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&STORE_PACKAGE_STORE),
        evidence: &["src/store/mod.rs", "docs/parity/store.adoc"],
        scope: "Ruby-host-only transport: rubyzip and archive host IO.",
        aliases: &["store-package"],
    },
    CapabilityEntry {
        id: "store.http_cache",
        area: CapabilityArea::Library,
        title: "Store HttpCache",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&STORE_HTTP_CACHE),
        evidence: &["src/store/mod.rs", "docs/parity/store.adoc"],
        scope: "Ruby-host-only transport: HTTP client integration around the Ruby Net/HTTP stack.",
        aliases: &["store-http-cache"],
    },
    CapabilityEntry {
        id: "store.source.repository",
        area: CapabilityArea::Library,
        title: "Store sources, repositories and mirrors",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&STORE_SOURCE_REPOSITORY),
        evidence: &["src/store/mod.rs", "docs/parity/store.adoc"],
        scope: "Ruby-host-only transport: Source, Repository and Mirror read host HTTP, directory and zip transports.",
        aliases: &["store-source", "store-repository", "store-mirror"],
    },
    CapabilityEntry {
        id: "store.format_serializers",
        area: CapabilityArea::Library,
        title: "Store format serializers",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&STORE_FORMAT_SERIALIZERS),
        evidence: &["src/store/mod.rs", "docs/parity/store.adoc"],
        scope: "Ruby-host-only serializer registry: dispatches over Ruby Marshal/YAML/XML model adapters.",
        aliases: &["store-format-serializers"],
    },
    CapabilityEntry {
        id: "store.compression",
        area: CapabilityArea::Library,
        title: "Store compression",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&STORE_COMPRESSION),
        evidence: &["src/store/mod.rs", "docs/parity/store.adoc"],
        scope: "Ruby-host-only: compression binds host zlib/gzip stream helpers.",
        aliases: &["store-compression"],
    },
    CapabilityEntry {
        id: "liquid.drops",
        area: CapabilityArea::Library,
        title: "Liquid drop projection",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/portable/liquid.rs",
            "tests/liquid_drop.rs",
            "tests/model_semantics_parity.rs",
        ],
        scope: "Declared attributes project into drop values, nested models and collections liquefy recursively, declarative attribute-only mappings add keys, and bracket fetch resolves exposed keys or nil.",
        aliases: &["liquid-drop-projection"],
    },
    CapabilityEntry {
        id: "liquid.indexed-binding",
        area: CapabilityArea::Library,
        title: "Liquid indexed-access bindings and host callbacks",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/portable/liquid.rs",
            "tests/liquid_drop.rs",
            "tests/liquid_parity.rs",
            "tests/fixtures/liquid_parity/cases.json",
        ],
        scope: "Declarative indexed-access bindings over a collection attribute (integer index with Ruby Array#[] semantics or string lookup through an optional key attribute), bracket fetch by string or integer key, and the LiquidTemplateRenderer/LiquidIndexAccess callback contracts.",
        aliases: &["liquid-indexed-binding", "liquid-indexed"],
    },
    CapabilityEntry {
        id: "liquid.template",
        area: CapabilityArea::Library,
        title: "Liquid template rendering",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&LIQUID_TEMPLATE),
        evidence: &["src/portable/liquid.rs", "docs/parity/libraries.adoc"],
        scope: "Ruby-host-only: Liquid template parsing and rendering require the Liquid gem host. The portable render_liquid_template dispatches through a LiquidTemplateRenderer callback and refuses without one.",
        aliases: &["liquid-template-rendering"],
    },
    CapabilityEntry {
        id: "liquid.custom-drop",
        area: CapabilityArea::Library,
        title: "Liquid custom drop classes",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&LIQUID_CUSTOM_DROP),
        evidence: &["src/portable/liquid.rs", "docs/parity/libraries.adoc"],
        scope: "Ruby-host-only: liquid_class custom drop classes and LiquidDropAlreadyRegisteredError/LiquidClassNotFoundError registration are Ruby host mechanisms; declarative drop mappings cover the portable subset.",
        aliases: &["liquid-custom-drop-classes"],
    },
    CapabilityEntry {
        id: "liquid.indexed-access",
        area: CapabilityArea::Library,
        title: "Liquid::IndexedAccess custom [] lookup",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&LIQUID_INDEXED_ACCESS),
        evidence: &["src/portable/liquid.rs", "docs/parity/libraries.adoc"],
        scope: "Ruby-host-only: the IndexedAccess module delegates liquid_fetch to a user-defined Ruby [] method; portable callers declare a LiquidIndexBindings entry or implement the host callback.",
        aliases: &["liquid-indexed-access-module"],
    },
    CapabilityEntry {
        id: "vformat.mapping-dsl",
        area: CapabilityArea::Library,
        title: "VFormat mapping DSL and transform",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&FORMAT_VFORMAT_MAPPING_DSL),
        evidence: &["src/vformat/mod.rs", "src/vcard/mod.rs", "docs/parity/libraries.adoc"],
        scope: "Ruby-host-only model declarations: vformat do mappings, FormatRegistry registration and Transform over Ruby model classes; portable codecs read and write the content-line document graph.",
        aliases: &["vformat-dsl", "vformat-host-mapping"],
    },
    CapabilityEntry {
        id: "vobject.mapping-dsl",
        area: CapabilityArea::Library,
        title: "vObject mapping DSL and transform",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&FORMAT_VOBJECT_MAPPING_DSL),
        evidence: &["src/vobject/mod.rs", "docs/parity/libraries.adoc"],
        scope: "Ruby-host-only model declarations: the vobject do mapping DSL compiler, Mapping/MappingRule and Transform over Ruby model classes; portable codecs and typed models cover the shipped mappings.",
        aliases: &["vobject-dsl", "vobject-host-mapping"],
    },
    CapabilityEntry {
        id: "vcard.host-classes",
        area: CapabilityArea::Library,
        title: "vCard host model classes",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&FORMAT_VCARD_HOST_CLASSES),
        evidence: &["src/vcard/mod.rs", "tests/content_lines_parity.rs", "docs/parity/libraries.adoc"],
        scope: "Ruby-host-only model definitions: Lutaml::Vcard::Card/Property/Name/Organization/Address classes and adapter resolver registration; the portable typed models cover the shipped mappings.",
        aliases: &["vcard-host-models"],
    },
];

/// Host-only feature bridge entries (lutaml/lutaml-rs#228). Each of the
/// sixteen reviewed `ruby-host-only` inventory rows has one entry here; the
/// bridgeable rows document the callback contract that lets the engine run
/// them through a host bridge, and the two boundary rows stay refused by
/// name.
pub static HOST_CAPABILITIES: &[CapabilityEntry] = &[
    CapabilityEntry {
        id: "host.protocol",
        area: CapabilityArea::Host,
        title: "Versioned host callback protocol",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/host.rs",
            "tests/host_bridge.rs",
            "docs/parity/host-bridge.adoc",
        ],
        scope: "Version 1 host callback ABI: HostFeature atoms for the sixteen ruby-host-only inventory rows, typed HostCall requests and HostReply responses, the HostBridge trait, closure-backed HostBindings, JSON wire encode/decode with protocol-version checks and the host.protocol refusal clause.",
        aliases: &["host-protocol", "host-callbacks", "host-bridge"],
    },
    CapabilityEntry {
        id: "host.custom-method",
        area: CapabilityArea::Host,
        title: "Custom serialization hook callbacks",
        status: CapabilityStatus::Supported,
        clause: None,
        evidence: &[
            "src/host.rs",
            "src/plan/mod.rs",
            "src/executor/hydrate.rs",
            "src/executor/emit.rs",
            "tests/host_bridge.rs",
            "tests/fixtures/host_bridge_parity/cases.json",
            "tests/fixtures/host_bridge_parity/generate.rb",
        ],
        scope: "Declared key-value `custom` hook slots execute through an installed HostBridge: read hooks receive the wire value and current model fields and return attribute updates; write hooks receive the model fields and current output document and return the wire value or updated document. The plan gate is direction-aware, so a model runs only when every hook needed by that phase is handled. Ruby-generated custom-serialization JSON fixtures replay on the native plan lane with mock host callbacks. Without a bridge the existing model.custom-method refusal applies; XML custom-method rows and the Ruby Magnus binding remain host-side (lutaml/lutaml#2140).",
        aliases: &["host-custom-method", "host-custom-methods", "host-hooks"],
    },
    CapabilityEntry {
        id: "host.transform",
        area: CapabilityArea::Host,
        title: "Host value transform callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/host.rs",
            "src/executor/hydrate.rs",
            "src/executor/emit.rs",
            "tests/host_bridge.rs",
            "tests/fixtures/host_bridge_parity/cases.json",
            "tests/fixtures/host_bridge_parity/generate.rb",
        ],
        scope: "Host import (wire to model) and export (model to wire) transforms registered by `(model, attribute, direction)` execute on key-value plan rows during hydration and emission, with Ruby-generated transform fixtures replayed through a mock host bridge. Ruby's v2 exporter still refuses transform declarations by name (model.value-transformer), so no plan wire carries a transform yet; the Ruby Magnus binding and declaration spelling remain follow-up work (lutaml/lutaml#2140).",
        aliases: &["host-transforms", "host-transforms-ruby-proc", "host-value-transformer"],
    },
    CapabilityEntry {
        id: "host.executable-default",
        area: CapabilityArea::Host,
        title: "Executable default callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/host.rs",
            "src/executor/hydrate.rs",
            "tests/host_bridge.rs",
        ],
        scope: "An absent Set row with no static default consults a registered `(model, attribute)` executable-default handler during hydration and casts or stores the returned neutral value. Proc/lambda declarations still refuse by name (model.executable-default); DefaultBindings constants remain the declaration-level route.",
        aliases: &["host-defaults", "host-executable-default"],
    },
    CapabilityEntry {
        id: "host.evolution-hook",
        area: CapabilityArea::Host,
        title: "Executable evolution hook callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned evolution-hook call kind and dispatch for `wire_merge with:` and `detect_version` blocks; an unhandled call refuses with model.evolution-executable. LML declarations carrying executable evolution still refuse by name, so the ABI is exercised at the contract layer only.",
        aliases: &["host-evolution", "host-evolution-executable"],
    },
    CapabilityEntry {
        id: "host.delegate",
        area: CapabilityArea::Host,
        title: "Delegated attribute callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned delegate read/write call kind and dispatch keyed by `(model, attribute, direction)`; unhandled calls refuse with model.delegate. LML `delegate` declarations still refuse by name.",
        aliases: &["host-delegates", "host-delegate"],
    },
    CapabilityEntry {
        id: "host.derived-attribute",
        area: CapabilityArea::Host,
        title: "Derived attribute callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned derived-attribute read call kind and dispatch keyed by `(model, attribute)`; unhandled calls refuse with model.derived-attribute. LML `derived_attributes` declarations still refuse by name.",
        aliases: &["host-derived", "host-derived-attribute"],
    },
    CapabilityEntry {
        id: "host.collection",
        area: CapabilityArea::Host,
        title: "Custom collection class callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned collection-operation call kind and dispatch keyed by `(model, attribute, operation)`; unhandled calls refuse with model.custom-collection. Custom collection bindings remain metadata-only on the declaration path.",
        aliases: &["host-collections", "host-custom-collections"],
    },
    CapabilityEntry {
        id: "host.reference",
        area: CapabilityArea::Host,
        title: "Type::Reference resolution callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &[
            "src/host.rs",
            "src/executor/cast.rs",
            "tests/host_bridge.rs",
        ],
        scope: "Versioned reference-resolution call kind (declaring model, attribute, target model id and key) for Store-backed Type::Reference; unhandled calls refuse with model.type-reference. LML attribute-level `reference` metadata still refuses in the portable materializer.",
        aliases: &["host-references", "host-type-reference"],
    },
    CapabilityEntry {
        id: "host.runtime-register",
        area: CapabilityArea::Host,
        title: "Runtime register callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned runtime-register operation call kind and dispatch; unhandled calls refuse with model.runtime-register. Bundle-level runtime_register declarations still refuse by name.",
        aliases: &["host-register-runtime"],
    },
    CapabilityEntry {
        id: "host.namespace-binding",
        area: CapabilityArea::Host,
        title: "Live namespace binding callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned namespace-binding operation call kind and dispatch; unhandled calls refuse with model.namespace-binding. Bundle-level namespace_binding declarations still refuse by name.",
        aliases: &["host-namespace-ruby-binding"],
    },
    CapabilityEntry {
        id: "host.consolidation",
        area: CapabilityArea::Host,
        title: "Consolidation map callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned consolidation operation call kind and dispatch; unhandled calls refuse with model.consolidation. LML consolidation declarations still refuse by name.",
        aliases: &["host-consolidations"],
    },
    CapabilityEntry {
        id: "host.organization",
        area: CapabilityArea::Host,
        title: "Collection organization callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned organization operation call kind and dispatch; unhandled calls refuse with model.organization. LML organization declarations still refuse by name.",
        aliases: &["host-organizations"],
    },
    CapabilityEntry {
        id: "host.imperative-element-order",
        area: CapabilityArea::Host,
        title: "Imperative element order callbacks",
        status: CapabilityStatus::Partial,
        clause: None,
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Versioned imperative element-order call kind and dispatch keyed by `(model, attribute, operation)`; unhandled calls refuse with model.imperative-element-order. Declarative ordered_content remains the portable route.",
        aliases: &["host-element-order"],
    },
    CapabilityEntry {
        id: "host.class-allocation-guard",
        area: CapabilityArea::Host,
        title: "Ruby class allocation guard boundary",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&TYPE_UNINITIALIZED_CLASS_GUARD),
        evidence: &["src/host.rs", "tests/host_bridge.rs"],
        scope: "Explicit host boundary: the Ruby class allocation guard is host object-allocation behavior, not a portable value type, so no callback is dispatched and the row refuses by clause type.uninitialized-class-guard.",
        aliases: &[
            "type.uninitialized-class-guard",
            "uninitialized-class-guard",
            "host-uninitialized-class-guard",
        ],
    },
    CapabilityEntry {
        id: "host.native-bridge",
        area: CapabilityArea::Host,
        title: "Ruby native seam boundary",
        status: CapabilityStatus::RubyHostOnly,
        clause: Some(&LIBRARY_NATIVE_BRIDGE),
        evidence: &[
            "src/host.rs",
            "src/lanes/mod.rs",
            "tests/host_bridge.rs",
            "docs/parity/host-bridge.adoc",
        ],
        scope: "Explicit host boundary: the Ruby-side native seam converts models and mappings to the plan wire and hydrates/emits through the bundled extension in lutaml/lutaml; the portable contract is the plan wire plus this host callback bridge, and the seam itself refuses by clause library.native-bridge when addressed as a portable feature.",
        aliases: &[
            "library.native-bridge",
            "native-bridge",
            "native-bridge-seam",
            "host-library-native-bridge",
        ],
    },
];

/// The supported plan formats in stable display order.
pub static SUPPORTED_PLAN_FORMATS: &[&str] =
    &["xml", "json", "yaml", "yamls", "jsonl", "toml", "hash"];

// ---- Lookup and refusal helpers ---------------------------------------------

fn normalize_name(raw: &str) -> String {
    let lowered = raw.trim().to_ascii_lowercase().replace(['_', ' '], "-");
    match lowered.as_str() {
        "json-ld" => "jsonld".to_owned(),
        "yaml-ld" => "yamlld".to_owned(),
        "json-line" | "json-lines" | "jsonl-stream" => "jsonl".to_owned(),
        "yaml-stream" | "yaml-streams" => "yamls".to_owned(),
        "v-format" => "vformat".to_owned(),
        _ => lowered,
    }
}

fn entry_matches(entry: &'static CapabilityEntry, query: &str) -> bool {
    let normalized = normalize_name(query);
    if normalized.is_empty() {
        return false;
    }
    if normalize_name(entry.id) == normalized {
        return true;
    }
    if let Some((_, tail)) = entry.id.split_once('.') {
        if normalize_name(tail) == normalized {
            return true;
        }
    }
    if entry
        .aliases
        .iter()
        .any(|alias| normalize_name(alias) == normalized)
    {
        return true;
    }
    entry
        .clause
        .is_some_and(|clause| normalize_name(clause.id) == normalized)
}

/// Look up a model matrix entry by id, alias or clause id.
pub fn model_capability(query: &str) -> Option<&'static CapabilityEntry> {
    MODEL_CAPABILITIES
        .iter()
        .find(|entry| entry_matches(entry, query))
}

/// Look up a format/execution matrix entry by id, alias or clause id.
pub fn format_capability(query: &str) -> Option<&'static CapabilityEntry> {
    let normalized = normalize_name(query);
    if normalized.starts_with("restriction.") {
        return model_capability("model.facets");
    }
    FORMAT_CAPABILITIES
        .iter()
        .chain(EXECUTION_CAPABILITIES.iter())
        .find(|entry| entry_matches(entry, query))
}

/// Look up any matrix entry by id, alias or clause id.
pub fn lookup(query: &str) -> Option<&'static CapabilityEntry> {
    let normalized = normalize_name(query);
    if normalized.starts_with("restriction.") {
        return model_capability("model.facets");
    }
    if normalized.starts_with("model.") || normalized.starts_with("choice") {
        if let Some(entry) = model_capability(query) {
            return Some(entry);
        }
    }
    if let Some(entry) = model_capability(query) {
        return Some(entry);
    }
    if let Some(entry) = format_capability(query) {
        return Some(entry);
    }
    LIBRARY_CAPABILITIES
        .iter()
        .find(|entry| entry_matches(entry, query))
        .or_else(|| {
            HOST_CAPABILITIES
                .iter()
                .find(|entry| entry_matches(entry, query))
        })
}

/// Projection of the model matrix.
pub fn model_capabilities() -> &'static [CapabilityEntry] {
    MODEL_CAPABILITIES
}

/// Projection of the format matrix.
pub fn format_capabilities() -> &'static [CapabilityEntry] {
    FORMAT_CAPABILITIES
}

/// Projection of the execution feature matrix.
pub fn execution_capabilities() -> &'static [CapabilityEntry] {
    EXECUTION_CAPABILITIES
}

/// Projection of the library matrix (path, store, content-line models and
/// Liquid boundaries).
pub fn library_capabilities() -> &'static [CapabilityEntry] {
    LIBRARY_CAPABILITIES
}

/// Projection of the host-only feature bridge matrix (lutaml-rs#228).
pub fn host_capabilities() -> &'static [CapabilityEntry] {
    HOST_CAPABILITIES
}

/// All matrix entries in model, format, execution, library and host order.
pub fn all_capabilities() -> Vec<&'static CapabilityEntry> {
    MODEL_CAPABILITIES
        .iter()
        .chain(FORMAT_CAPABILITIES.iter())
        .chain(EXECUTION_CAPABILITIES.iter())
        .chain(LIBRARY_CAPABILITIES.iter())
        .chain(HOST_CAPABILITIES.iter())
        .collect()
}

/// The named clause for a refused entry, if the query matches one.
pub fn refusal_clause(query: &str) -> Option<&'static RefusalClause> {
    lookup(query).and_then(|entry| entry.clause)
}

/// The refused entry for a query, if any.
pub fn refusal_for(query: &str) -> Option<&'static CapabilityEntry> {
    lookup(query).filter(|entry| {
        matches!(
            entry.status,
            CapabilityStatus::Refused | CapabilityStatus::RubyHostOnly
        )
    })
}

/// Resolve a clause id (or alias) to the static clause catalogue entry.
pub fn clause_by_id(id: &str) -> Option<&'static RefusalClause> {
    REFUSAL_CLAUSES
        .iter()
        .copied()
        .find(|clause| clause.id == id)
}

/// Build the structured refusal detail line.
pub fn clause_detail(clause: &RefusalClause, detail: impl AsRef<str>) -> String {
    format!("{CLAUSE_PREFIX}{}: {}", clause.id, detail.as_ref())
}

/// Recover a stable clause id from a structured detail line.
pub fn parse_refusal_clause(detail: &str) -> Option<&'static str> {
    let rest = detail.strip_prefix(CLAUSE_PREFIX)?;
    let id = rest
        .split_once(':')
        .map(|(id, _)| id)
        .unwrap_or(rest)
        .trim();
    clause_by_id(id).map(|clause| clause.id)
}

/// Build a structured refusal for a refused feature, or `None` when the
/// feature is supported/partial/unknown.
pub fn refuse(feature: &str, detail: impl AsRef<str>) -> Option<NamedRefusal> {
    let clause = refusal_clause(feature)?;
    Some(NamedRefusal::new(feature, clause, detail))
}

impl ContractError {
    /// The stable refusal clause id carried by this error's structured detail,
    /// if any.
    pub fn refusal_clause(&self) -> Option<&'static str> {
        self.detail.as_deref().and_then(parse_refusal_clause)
    }

    /// The static clause entry carried by this error, if any.
    pub fn refusal_clause_entry(&self) -> Option<&'static RefusalClause> {
        self.refusal_clause().and_then(clause_by_id)
    }
}

/// Recognized unsupported Ruby member keys for LML/portable validation.
///
/// Returns the named clause and the shared contract error reason that matches
/// the existing loader vocabulary.
pub fn model_member_refusal(key: &str) -> Option<(&'static RefusalClause, ErrorReason)> {
    let normalized = key.trim().to_ascii_lowercase().replace('-', "_");
    match normalized.as_str() {
        "liquid" | "liquid_class" | "liquid_mapping" | "liquid_drops" | "liquefiable"
        | "to_liquid" => Some((&MODEL_LIQUID, ErrorReason::UnsupportedMapping)),
        "consolidation"
        | "consolidations"
        | "consolidation_map"
        | "consolidate_map"
        | "consolidation_rules" => Some((&MODEL_CONSOLIDATION, ErrorReason::UnsupportedMapping)),
        "organization" | "organizes" | "organization_map" => {
            Some((&MODEL_ORGANIZATION, ErrorReason::UnsupportedMapping))
        }
        "delegate" | "delegates" => Some((&MODEL_DELEGATE, ErrorReason::UnsupportedMapping)),
        "derived" | "derived_attribute" | "derived_attributes" => {
            Some((&MODEL_DERIVED_ATTRIBUTE, ErrorReason::UnsupportedMapping))
        }
        "transform" | "transforms" | "value_transformer" | "value_transformers" => {
            Some((&MODEL_VALUE_TRANSFORMER, ErrorReason::UnsupportedMapping))
        }
        "when_attribute" => Some((&MODEL_WHEN_ATTRIBUTE, ErrorReason::UnsupportedMapping)),
        "value_map" => Some((&MODEL_VALUE_MAP, ErrorReason::UnsupportedMapping)),
        "proc" | "lambda" => Some((&MODEL_EXECUTABLE_DEFAULT, ErrorReason::LambdaDefault)),
        "with" | "custom_methods" | "method" | "callback" => {
            Some((&MODEL_CUSTOM_METHOD, ErrorReason::UnsupportedMapping))
        }
        "element_order" | "imperative_element_order" => Some((
            &MODEL_IMPERATIVE_ELEMENT_ORDER,
            ErrorReason::ImperativeElementOrder,
        )),
        "inheritance" | "parent" | "inherits" | "mapping_merge" | "inherit_mappings" => {
            Some((&MODEL_INHERITANCE_MERGE, ErrorReason::UnsupportedMapping))
        }
        "evolution" | "evolutions" | "evolution_steps" | "versions" | "model_versions" => {
            Some((&MODEL_EVOLUTION, ErrorReason::UnsupportedMapping))
        }
        "type_resolver" | "type_context" | "context" | "contexts" | "fallbacks" => {
            Some((&MODEL_TYPE_RESOLVER, ErrorReason::UnsupportedMapping))
        }
        "runtime_register" => Some((&MODEL_RUNTIME_REGISTER, ErrorReason::UnsupportedMapping)),
        "namespace_binding" => Some((&MODEL_NAMESPACE_BINDING, ErrorReason::UnsupportedMapping)),
        "validation_framework"
        | "validations"
        | "validation_profile"
        | "validation_profiles"
        | "remediation" => Some((&MODEL_VALIDATION_FRAMEWORK, ErrorReason::UnsupportedMapping)),
        _ => None,
    }
}

/// The supported plan formats in stable order.
pub fn supported_formats() -> &'static [&'static str] {
    SUPPORTED_PLAN_FORMATS
}

/// Whether a name resolves to a supported plan format
/// (`xml`, `json`, `yaml`, `toml`, `hash`).
pub fn is_plan_format(name: &str) -> bool {
    plan_format(name).is_ok()
}

/// The named clause for an unsupported or unknown format name, if any.
/// Supported formats return `None`.
pub fn format_refusal(name: &str) -> Option<&'static RefusalClause> {
    if let Some(entry) = lookup(name) {
        if entry.area == CapabilityArea::Format {
            if entry.status == CapabilityStatus::Refused {
                return entry.clause;
            }
            return None;
        }
    }
    // A refused entry reached through a model alias is not a format refusal.
    if let Some(clause) = refusal_clause(name) {
        if clause.id.starts_with("format.") {
            return Some(clause);
        }
    }
    Some(&FORMAT_UNSUPPORTED)
}

/// Require a supported matrix entry for a format name; refused and unknown
/// names return a structured `NamedRefusal` instead of a silent fallback.
pub fn require_format(name: &str) -> Result<&'static CapabilityEntry, NamedRefusal> {
    if let Some(entry) = lookup(name) {
        if entry.area == CapabilityArea::Format {
            if entry.status != CapabilityStatus::Refused {
                return Ok(entry);
            }
            let clause = entry.clause.unwrap_or(&FORMAT_UNSUPPORTED);
            return Err(NamedRefusal::new(
                name,
                clause,
                format!("format {name} is refused ({})", clause.message),
            ));
        }
    }
    if let Some(clause) = refusal_clause(name) {
        if clause.id.starts_with("format.") {
            return Err(NamedRefusal::new(
                name,
                clause,
                format!("format {name} is refused ({})", clause.message),
            ));
        }
    }
    Err(NamedRefusal::new(
        name,
        &FORMAT_UNSUPPORTED,
        format!("format {name} is not supported"),
    ))
}

/// Resolve a format name to its compiled [`PlanFormat`], refusing unsupported
/// and unknown names with a structured named clause.
pub fn plan_format(name: &str) -> Result<PlanFormat, NamedRefusal> {
    let normalized = normalize_name(name);
    let format = match normalized.as_str() {
        "xml" => Some(PlanFormat::Xml),
        "json" => Some(PlanFormat::Json),
        "yaml" | "yml" => Some(PlanFormat::Yaml),
        "yamls" => Some(PlanFormat::Yamls),
        "jsonl" => Some(PlanFormat::Jsonl),
        "toml" => Some(PlanFormat::Toml),
        "hash" => Some(PlanFormat::Hash),
        _ => None,
    };
    if let Some(format) = format {
        // Still verify the matrix entry is supported.
        let entry = lookup(name).ok_or_else(|| {
            NamedRefusal::new(
                name,
                &FORMAT_UNSUPPORTED,
                format!("format {name} is not supported"),
            )
        })?;
        if entry.status == CapabilityStatus::Supported {
            return Ok(format);
        }
        let clause = entry.clause.unwrap_or(&FORMAT_UNSUPPORTED);
        return Err(NamedRefusal::new(
            name,
            clause,
            format!("format {name} is refused ({})", clause.message),
        ));
    }
    match require_format(name) {
        Ok(_) => Err(NamedRefusal::new(
            name,
            &FORMAT_UNSUPPORTED,
            format!("format {name} has no compiled plan format"),
        )),
        Err(refusal) => Err(refusal),
    }
}

/// Look up a support entry for a model or format feature, returning a
/// structured refusal when the feature is refused.
pub fn check_feature(feature: &str) -> Result<&'static CapabilityEntry, NamedRefusal> {
    let entry = lookup(feature).ok_or_else(|| {
        NamedRefusal::new(
            feature,
            &FORMAT_UNSUPPORTED,
            format!("feature {feature} is not in the capability matrix"),
        )
    })?;
    if matches!(
        entry.status,
        CapabilityStatus::Refused | CapabilityStatus::RubyHostOnly
    ) {
        let clause = entry.clause.unwrap_or(&FORMAT_UNSUPPORTED);
        return Err(NamedRefusal::new(
            feature,
            clause,
            format!("feature {feature} is refused ({})", clause.message),
        ));
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_refused_entry_has_a_unique_registered_clause() {
        let mut seen = std::collections::BTreeSet::new();
        for entry in all_capabilities() {
            if matches!(
                entry.status,
                CapabilityStatus::Refused | CapabilityStatus::RubyHostOnly
            ) {
                let clause = entry
                    .clause
                    .unwrap_or_else(|| panic!("{} lacks clause", entry.id));
                assert!(clause_by_id(clause.id).is_some(), "{}", clause.id);
                assert!(seen.insert(clause.id), "duplicate clause {}", clause.id);
            } else {
                assert!(entry.clause.is_none(), "{} should not refuse", entry.id);
            }
            assert!(!entry.evidence.is_empty(), "{}", entry.id);
        }
    }
}
