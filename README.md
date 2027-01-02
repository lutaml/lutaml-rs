# lutaml-rs

## Bare-name facade crate

The repository also publishes the `lutaml` crate from `crates/lutaml`. It is a
facade that re-exports the complete `lutaml-rs` API under the bare ecosystem
name and forwards feature flags one-to-one:

```toml
[dependencies]
lutaml = "0.1.12"
```

Publish it with the `Release crate` workflow (`package: lutaml`, version
matching `crates/lutaml/Cargo.toml`); the root `lutaml-rs` crate remains the
implementation package.


## MSRV and feature lanes

The workspace declares `rust-version = "1.85"` (`lutaml-rs` and the `lutaml`
facade). The CI lanes pin the toolchain per feature set:

| Lane | Feature set | Rust toolchain |
|------|-------------|----------------|
| `native` | default (`generator`), `runtime` | 1.85.0 |
| `native-canon` | `canon` (`canon-rs =0.1.13`) | 1.85.0 |
| `native-xml`, `wasm-xml` | `xml` (moxml-rs document face) | 1.99.1 |
| `native-grammar` | `grammar` (parsanol 1.8, declares `rust-version = "1.86"`) | 1.99.1 |
| `wasm-json` | `wasm` | 1.85.0 |

The `xml` and `grammar` features are opt-in partly because their
dependencies require a newer compiler than the 1.85 baseline.

## Bounded-memory streaming

`lutaml_rs::stream` executes stream plans record by record with explicit
record/byte/time bounds, cooperative cancellation, pull backpressure and
per-record complement preservation: JSONL streams incrementally from any
`BufRead`; YAMLS streams document-at-a-time over the yeptris stream iterator
(feature `yaml`); XML streams repeated record elements incrementally through
the safe leptris-rs `SaxParser` chunk-feed API from any `Read` and emits
standalone record documents through the safe `XmlWriter` streaming sink
(native builds use `leptris` 1.10.41+; no separate `leptris` feature is
required for streaming). Single-document formats, wrapper-framed XML emission
(not implemented by the streaming record writer) and uncompiled lanes
refuse with named clauses (`stream.full-tree-required`,
`stream.lane-unavailable`, `stream.xml.unsupported-root-content`,
`stream.xml.wrapper-emit`); TOML documents can still stream within one
document through the teptris `Writer` (`toml_rt::dump_to` and generated
`write_<Model>_toml_to`). A plan-free XML event stream (`XmlEventReader`,
`visit_xml_events`, `XmlEventStats`) and per-run metrics (`XmlStreamMetrics`,
`XmlWriteMetrics`) expose measurable hooks for host layers such as
Metanorma::Document and MXG, and `stream-report --xml-file` profiles a real XML
document (events, depth, peak event, wall time, RSS). The WASM surface exposes
JSONL/YAMLS streaming and the same refusals (WebAssembly builds do not link
the XML engine). See
https://github.com/lutaml/lutaml-rs/blob/main/docs/streaming.adoc[`docs/streaming.adoc`]
for the supported shapes, engine envelope, bounds semantics and the
`cargo run --release --bin stream-report` benchmark/report command.

## Compact plan wire and precompiled plan blobs

`lutaml_rs::plan::wire` adds a versioned compact tagged JSON envelope and a
canonical binary CBOR encoding alongside the unchanged JSON plan graph wire.
Both carry a string table, preserve exact number spellings and object member
order, pin the schema (`lutaml.plan.wire`), wire version and plan version, and
decode through `PlanGraph::from_wire` from either JSON object, compact array or
the `LTPLAN01` binary blob. `PlanBlob` persists validated deterministic bytes
for cross-process reuse, `PlanCache` registers graphs and precompiled blobs
under a caller key, and `PlanGraphBuilder` / `PlanBuilder` construct typed plan
graphs directly without a wire round trip. See
https://github.com/lutaml/lutaml-rs/blob/main/docs/plan-wire.adoc[`docs/plan-wire.adoc`]
for the wire format, API, compatibility guarantees and the
`cargo run --release --bin plan-wire-bench` benchmark command.

## XML dependency

`moxml`, `parsanol`, `leptris`, `yeptris`, `teptris`, `regex`, and `sha2`
use caret ranges so a consumer's dependency graph can resolve shared
versions.

The `xml` feature, the `generator` build and the shared runtime XML tree
parser use the published `moxml` crate (locked at 0.1.19): `xml::tree::parse`
converts the moxml document arena into the flat execution tree. Native builds
also link `leptris` 1.10.41+ (target-gated to non-wasm targets) for the safe
chunk-feed `SaxParser` and `XmlWriter` streaming sink; earlier direct
libleptris SAX FFI declarations were removed once 1.10.41 shipped. The LML XML
transfer serializer keeps its direct writer — the moxml `Document::build` +
`to_xml_with` path allocates 4.5x the transfer bytes, over the perf-ledger
`lml.transfer_xml` budget — and the transfer reader keeps byte-offset source
spans because the live-model contract requires them.

## JSON profile

This crate consumes the `portable-exact-json-v1` profile of the LutaML
conformance contract: Integer, Decimal, Rational and Float values travel as
JSON strings in their plain lexical form (`"0.15"`, never `"0.15e1"`). Ruby's
default `to_json` emits the `ruby-native-v1` profile instead (numeric JSON,
and `BigDecimal#to_json` exponent spellings such as `"0.15e1"`). That output is
refused, not coerced; the decode error names both profiles. Export with the
portable profile on the Ruby side. See `docs/_references/lml-conformance.adoc`
in lutaml/lutaml.



## Cross-runtime capability and version matrix

The shared runtime matrix — Ruby `lutaml` 0.12.x, Rust `lutaml-rs` 0.1.x,
Python `lutaml` 0.1.x, TypeScript/Node `lutaml` 0.1.x, and the WASM binding —
is published in lutaml/lutaml at
https://github.com/lutaml/lutaml/blob/main/docs/runtime-matrix.adoc[`docs/runtime-matrix.adoc`].
Capability-level parity across the binding repositories (Python, Ruby, Node-WASM)
is asserted through shared fixtures in `tests/graph_bindings.rs`,
`tests/grammar.rs`, and `tests/registry.rs`; `docs/parity/inventory.yaml` is the
reviewed per-feature join key for Ruby parity.

## Canonical equivalence

The optional `canon` feature consumes the published `canon-rs` crate `=0.1.13`
as the Rust-native port of the Ruby `canon` contract: XML inclusive C14N 1.1,
JSON RFC 8785 JCS, deterministic key-sorted YAML, SHA-256 digests, and
structured comparison. It is off by default; the default build's dependency
surface is unchanged (`cargo test --features canon` runs the canon suites).

The `lutaml_rs::canon` module provides:

- `Format` for XML/JSON/YAML with shared `PlanFormat`, LML `ModelFormat`, and
  name mapping, plus `parse_profile` for the five canon match profiles.
- `canonical_form`, `canonical_bytes`, and `canonical_digest` (and
  `ruby_canonical_form` / `ruby_canonical_digest` for Ruby `Canon` parity).
- `equivalent` / `equivalent_with_profile` and structured `diff` /
  `diff_with_profile` / `compare` over `canon_rs`, wrapped in `CanonError`
  with `ErrorReason` conversion (`to_contract_error`).
- `diff_json` / `comparison_json`: the shared binding JSON comparison object.

`tests/canon.rs` pins canonical forms, digests, profile behavior, and error
mapping. `tests/canon_lens_laws.rs` is the Rust-native lens-laws oracle
(GetPut, PutGet, PutPut, edit-aware put, and complement stability where
representable) over plan hydrate/emit (KV JSON/YAML and XML), the portable
runtime, and the executable LML codecs — no Ruby subprocess is used. The
`native-canon` CI job runs these locked tests.

Bindings expose the same identities behind their own opt-in `canon` feature:
Python `canonical_form` / `canonical_digest` / `canonical_equivalent` /
`canonical_diff`; Ruby `Lutaml::Native.canonical_form` /
`canonical_digest` / `canonical_equivalent` /
`canonical_equivalent_with_profile` / `canonical_diff`; and WASM
`portable_canonical_form` / `portable_canonical_bytes` /
`portable_canonical_digest` / `portable_equivalent` /
`portable_equivalent_with_profile` / `portable_diff_json`. Binding default
builds keep their previous dependency surface.


## Explicit model choices

The optional v2 `choices` declaration uses version 1, validation `explicit`,
and ordered groups (`min`, `max`, `format`, `members`). A null maximum is
unbounded. Members name one declared `attribute` or carry one nested `choice`.
Bundles must advertise `model.choices.v1`. Generated models expose explicit
validation; constructors and codecs defer group checks. Existing field/type
validation remains independent. Nested alternatives, false values, finite
collection batches, optional empty collections and XML render policies follow
the Ruby source algorithm. Unsupported metadata is refused.

The source-produced fixture records each construction, JSON read/write and
XML read/write phase separately. Passing this fixture establishes those
cases, not full OMML or arbitrary custom-value-type compatibility.


Unbound named string values with one nonempty string `enumeration` facet
reuse the static enum realization in model, JSON and XML emitters. Input
bundle identity is unchanged. Explicit bindings take precedence; other
facet sets and cast semantics retain the trusted-binding requirement.
The OMML fixture checks actual scalar values, qualified XML names and
native refusals; it does not claim a complete OMML graph migration.

## Live instance graph bindings

`lutaml_rs::graph` provides the language-independent live instance graph
kernel from issue #49: `GraphSchema`/`ModelSpec`/`AttributeSpec` registration,
stable `NodeId` handles (`NodeView`/`HostView`), `get`/`set`/`insert`/
`remove`/`move`/`link`/`unlink`/`clear` operations, path compilation to lenses,
snapshot/restore, dirty sets and mutation logs, complement residue, cycle
checks, and the shared `GraphRequest`/`GraphResponse` JSON protocol. Casting,
validation, mutation ordering, and deterministic `ErrorCode`s live only in
this kernel.

Host bindings project the exact same handles and operation JSON:

- Python (`lutaml/lutaml-py`): `lutaml.Graph` / `lutaml.NodeView` / `lutaml.GraphError`
  with `execute_json`, direct methods, path methods, `compile_path`, and
  `to_neutral`/`from_neutral` value-map conversion (`lutaml_rs` re-exports the
  same names).
- Ruby (bundled native extension in the `lutaml/lutaml` base gem):
  `Lutaml::Native::Graph` / `NodeView` / `GraphError` with `execute_json`,
  direct methods, path methods, and neutral conversion helpers.
- WASM/TS (`src/graph/wasm.rs`, `src/wasm/graph.mjs`): numeric graph handles,
  `graph_execute_json`/`graph_apply_json`, node-view JSON exports, and thin
  `Graph`/`NodeView` JS classes compatible with the same operation JSON.

`tests/fixtures/graph/binding_sequence.json` pins the same request sequence,
responses, and byte-identical snapshot; Rust (`tests/graph_bindings.rs`),
Python (`lutaml-py` `tests/test_graph.py`), Ruby
(`lutaml` `ext/lutaml_rs_native/spec/graph_spec.rb`), and Node-WASM
(`tests/wasm_graph/run.mjs`) all assert identical output.

Path lenses address nodes, attribute slots, collection entries
(`items[0].name`, escaped segments), and structural selectors:
`@children`, `@children[i]`, `@links`, `@links[i]`, and `@residue` (escaped
`\@children` stays a literal attribute name). Structural paths support
get/set/insert/remove/move/clear through the shared operation protocol; host
bindings expose the compiled lens metadata through `compile_path`.
`InstanceGraph::delta_put`/`delta_put_json` produce snapshot parity against
a previous snapshot using the dirty sets, and `Executor::delta_put` (plus
`lutaml_rs::edit::{delta_put, delta_put_json}`) provides incremental plan
documents with byte/value parity to full emission and named refusal clauses.
The capability matrix and refusal clauses are recorded in
`docs/parity/editing.adoc`. Dirty-state materialization is exposed as neutral
maps (`InstanceGraph::dirty_value`, `mutation_log_value`, and the host
`dirty`/`mutation_log` methods).

## Live models on the incremental tier with source offsets

`lutaml_rs::lml::live` (issue #1702) loads `.lml` text into a `LiveModel`:
every document instance becomes a node of the `graph` kernel with its
declared model class and a `SourceSpan` (byte offsets plus one-based
line/column range) on the node metadata. `LiveModel::apply` runs graph
`set`/`insert`/`remove`/`move` operations and splices the smallest source
range that expresses the edit, shifting the span tables and document
positions incrementally. `LiveModel::put()` is the canonical full
re-emission; on canonical sources the incrementally edited `source()` equals
`put()` byte for byte. `LiveModel::validate()` and failed edits report
diagnostics anchored to real spans for syntax (`parse/LML-*`), schema,
type (`validation/LML-V04`), and validation (`validation/LML-V*`) errors, and
unmodeled instance comments/definitions stay in graph residue slots.

Gaps: JSON/YAML LML transfers and the XML codec tree are unpositioned;
declaration edits, node creation/deletion, links, and node-valued attribute
edits are refused as `live/unsupported_shape` rather than guessed; inserted
lines assume canonical layout; the line index is rebuilt per edit.

## Grammar pipeline

The optional `grammar` feature integrates parsanol 1.8 as the PARG
grammar pipeline. It is not part of the default feature set because
parsanol declares `rust-version = "1.86"` while this crate and the baseline
native lane pin 1.85; the feature is exercised by the `native-grammar` CI
job on its own toolchain and must be enabled explicitly
(`cargo test --features grammar`).

The pipeline provides:

- `grammar::artifact`: verified loading of `.parg` sources, sealed JSON
  envelopes, and packed `PARGBIN1` (`.pargc`) carriers with checksum,
  `source_hash`, and `semantics_hash` verification; a `(source_hash,
  semantics_hash)` artifact cache; and pack/unpack verification.
- `grammar::lens`: native `GrammarLens` execution over the PARG bindings
  wire for Get (`parse_and_bind`, text-valued leaves such as `"007"`),
  Put (`render_templates` parity, including the `false` versus `nil` rule
  and missing-template refusals), RFC 8785 canonical JSON/SHA256 identity,
  and the artifact `render`/`derive` hooks.
- `grammar::trivia`: the option-(c) lens-level trivia side channel.
  `parse_with_trivia` returns `(bound_map, trivia)` and `write_with_trivia`
  takes both, re-anchoring captured comment spans by model-node identity
  and emitting them verbatim at the anchor.
- `grammar::constrained`: grammar-constrained generation derived from the
  same verified artifact (and optional LML grammar-bindings declaration):
  `ConstraintDescriptor` pins the identity, root, terminals, bindings, and
  canonical descriptor digest; `ConstrainedDecoder` reports the allowed
  next characters, allowed grammar terminals, completion state, allowed
  tokens for a vocabulary, and deterministic generation for an input
  prefix. Stale/mismatched artifact identities and tampered descriptors
  are refused. The descriptor and decoder are exposed through the Ruby
  `Lutaml::Native::ConstrainedDecoder` class, the WASM
  `portable_grammar_constrained_*` exports, and the Python
  `grammar_constrained_*` functions (optional `grammar` feature).
- `lml::parser`: the native LML parser boundary over the sealed LML PARG
  artifact, with structured `Diagnostic` records matching the Ruby
  `Lutaml::Lml::Diagnostic` catalog and the pre-parse block-comment
  validation (`parse/LML-002`).

The sealed LML artifact (`lml.artifact.json`, entry `diagram`) is not
embedded in this crate; callers supply its path or bytes to `LmlParser`.
The parser returns the parsanol shape tree. Transforming that tree into the
document graph, the `include <path>` splice with cycle and flat-namespace
collision diagnostics, and per-file SHA256 manifests depend on the sealed
artifact and the document-graph contract and are not faked here.

The trivia capture wire is a lens-level fallback over parsanol 1.8's
`parse_shape` comment units because parsanol does not yet expose a dedicated
structured capture API (parsanol-rs#172) or a trivia channel on
`render_templates` (parsanol-rs#915); incremental re-anchoring belongs to
parsanol-rs#798. The captured text keeps its parser spelling, and the
following source line terminator is carried separately so the writer can
preserve layout without modeling comment syntax.


### Grammar-declared security bounds

A `grammar` declaration may declare parsing and traversal security bounds
(lutaml/lutaml#1700). They are enforced before materialization in the native
LML text parser, the sealed-artifact LML parser, grammar lenses, JSON/YAML/XML
transfers, runtime hydration, and executable codecs:

```lml
grammar ini {
  source "ini.parg"
  root main
  rule section -> Section
  max_input_bytes 65536
  max_tree_depth 64
  max_collection_length 1000
  max_recursion_depth 32
  max_nodes 10000
}
```

The nested form `bounds { max_tree_depth 64 ... }` is equivalent. Every bound
has a documented conservative default, used when a grammar does not declare
it (and when no grammar is involved); per-grammar overrides need no
environment variables:

| LML key | Default | Structured error code |
|---|---|---|
| `max_input_bytes` | 16 MiB | `security/LML-S01` |
| `max_tree_depth` | 65,536 | `security/LML-S02` |
| `max_collection_length` | 65,536 | `security/LML-S03` |
| `max_recursion_depth` | 1,024 | `security/LML-S04` |
| `max_nodes` | 1,000,000 | `security/LML-S05` |

The defaults exceed the crate's documented 20,000-level heap-bounded XML
traversal while bounding input size, tree shape, collection lengths, node
counts, and stack-recursive walkers. Bounds are carried in the document graph
(`LmlGrammarDeclaration::bounds`), the sealed artifact envelope (`bounds` or
`security_bounds`), and the runtime/compiled model. Callers can override them
with `parse_lml_with_bounds`, `from_*_with_bounds`, `GrammarLens::with_bounds`,
`LmlParser::with_bounds`, `ModelCodec::with_bounds`, and
`LmlRuntime::try_hydrate_with_bounds`; bindings expose the fields through
`GrammarLens#bounds` / `Lutaml::Native.default_security_bounds` (Ruby), the
compiled-model metadata `grammars`/`security_bounds` (Python), and
`portable_security_bounds_json` / `portable_grammar_values_with_bounds`
(WASM). A refusal is a structured error carrying the code above and the
exceeded bound name.

## Performance ledger

`bench/` contains the repeatable performance benchmark harness
(`perf-ledger`), deterministic expressir-shaped and LML fixtures, committed
baseline ledgers with environment metadata, documented budgets, and a CI gate
that fails on regressions. Run `python3 bench/scripts/compare_ledger.py` against
a fresh `perf-ledger --format json --out FILE` run; see `bench/README.md` for
the workloads, min-of-N methodology, budget thresholds and the owner-approved
ledger refresh procedure (CI never rewrites the ledger).

## Declarative document registry

`lutaml_rs::registry` implements the SOTA 2027 declarative document registry
(lutaml/lutaml#1701). `Registry` binds `DocumentDeclaration`s to extensions,
media types, content probes, and model roots with deterministic precedence:
explicit declaration, then media type, then model root, then extension, then
content probe; within a tier higher `priority` wins and equal-priority ties
are refused with a structured `RegistryError::Ambiguous`. Unknown matches
return `RegistryError::Unknown` or `NoEvidence`.

Built-in declarations cover XML, JSON, YAML, TOML, INI, and LML. `Registry::parse`
dispatches through the existing parsers (XML element tree, exact JSON value
parser, YAML tree parser, TOML reader, LML parser, built-in INI reader), and
`FormatKind::plan_format()` maps XML/JSON/YAML/TOML to the existing
`PlanFormat` for the executor and lane probes. Grammar-defined formats parse
through a `GrammarLens` registered with `RegistryBuilder::register_grammar`
when the `grammar` feature is compiled. No environment variable selects a
parser or lane.

`registry::wire::detect_json` defines the language-neutral JSON protocol,
exposed as `lutaml.registry_detect_json` (Python),
`Lutaml::Native.registry_detect_json` (Ruby), and `registry_detect_json`
(WASM). `tests/fixtures/registry/decisions.json` is replayed identically by
Rust, Python, Ruby, and Node-WASM tests. See `docs/registry.adoc` for the
declaration model, precedence table, parser/feature matrix, wire protocol, and
binding gaps.

## Capability matrices and named refusals

`lutaml_rs::capability` records the model/validation and serialization-format
capability matrices for issues #72 and #73, with each feature marked
`supported`, `partial`, `refused` or `ruby-host-only`, parity evidence paths,
and a stable named refusal clause for refused or Ruby-host-only features.
Unsupported declarations and formats refuse with a structured
`refused clause <id>: <detail>` marker that `ContractError::refusal_clause()`
recovers; `capability::require_format`, `capability::plan_format` and
`registry::format_capability` return a `NamedRefusal` instead of silently
falling back. The rendered matrices are in `docs/parity/model-formats.adoc`;
`docs/parity/inventory.yaml` remains the separate reviewed inventory.

The sixteen `ruby-host-only` rows have a versioned host callback bridge in
`lutaml_rs::host` (issue #228): `HostFeature` atoms, a protocol-versioned
`HostCall`/`HostReply` JSON wire, the `HostBridge` trait and closure-backed
`HostBindings`, plus plan-executor dispatch for custom `with:` hooks, value
transforms and executable defaults with a direction-aware gate. Unbridged
calls refuse with their named clause. The contract and feature matrix are
rendered in `docs/parity/host-bridge.adoc`.

## External model schema lowering

`lutaml_rs::lml::ModelSchema` lowers an external runtime-neutral
`model_schema.json` (the ceradoc-rs shared contract, issue #106) into LML
documents and executable codecs. `ModelSchema::parse_json` validates the
version-1 layer schema, and `lower_layer` (or `lower_layer_prefixed`) returns a
`LoweredLayer` exposing the `LmlDocument`, `LmlRuntime`, per-class `ModelCodec`
handles, `validate_json`/`validate_value`, and the `InstanceGraph` `GraphSchema`
projection through `to_graph_schema`. Lowering supports scalar, nested model,
collection, polymorphic (`poly`), `poly_scalar` and passthrough attributes,
discriminator-keyed wire JSON (`wire_key` / `discriminator_attr`), wire
renames, declared defaults including `render_nil` rules, and layer prefixes.
The portable declaration API (`LmlDocument::from_json`,
`PortableDeclaration::load_json`) accepts the same schema shapes directly. The
supported attribute kinds and lowering rules are documented in
`docs/parity/lml-tooling.adoc`; `tests/model_schema_lowering.rs` covers
lowering, discriminator emission, defaults and null rules, passthrough
preservation, polymorphic dispatch, JSON-transfer round trips and the
graph-schema projection.

## Serialization lanes

`lutaml-rs` orchestrates the Rust serialization lane family explicitly through
the plan wire; lane crates are never absorbed:

| Format | Lane | Feature | Supported plan rows | Refused shapes |
|---|---|---|---|---|
| XML | `leptris-rs` | `leptris` | `scalar`, `collection_native`, `nested`, `ordered_deferred`, `raw`, `content`, `content_deferred`, `attribute` (namespaces, attributes, nested collections, ordered content with `element_order`) | `spelling`, `collection_cb`, `child_deferred`, `custom_method`, `polymorphic`, `wildcard_any`, `instance_dependent`, ordered models without `element_order` |
| JSON / YAML | `yeptris` kernels | `yaml` (aliases `json`, `yeptris`) | `scalar`, `model`, `child_map`, `unmapped` | custom hooks, unbound custom types, runtime value-map overrides |
| TOML | `teptris` | `toml` | `scalar`, `model`, `child_map`, `unmapped` | custom hooks, unbound custom types, runtime value-map overrides, null values (`render_nil as_nil`, null defaults) |
| Hash | host (no external lane) | always | key-value rows | the key-value refusal gates |

`lanes` enables all three native lanes. Lane selection is by plan format and
compiled capability only — no environment variable switches lanes. Unsupported
shapes refuse through the plan gates (`Refusal::UnsupportedShape` /
`Refusal::XmlRowNotSerializable`) or `ExecutionError::LaneUnavailable` when the
lane feature is not compiled, so a host can fall back to the Ruby reference
path. Capability probes and per-format vocabulary live in `lutaml_rs::lanes`
(`capability`, `capabilities`, `lane_refusals`). The native lane adapters
require the engine shared libraries (`LEPTRIS_LIB_PATH`, `YEPTRIS_LIB_PATH`,
`TEPTRIS_LIB_PATH`); the neutral XML tree executor (`Executor::hydrate` /
`Executor::emit` on XML plans) works without any lane feature.
