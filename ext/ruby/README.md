# lutaml-rs Ruby bindings

From this directory in a lutaml-rs checkout, run `bundle install` and
`bundle exec rake compile:dev spec`. Building from source uses Rust, Ruby
headers, and the root crate through a Cargo path dependency.

`require "lutaml_rs"` loads the native extension. Use
`LutamlRs.validate_bundle` to report the compiled bundle's identity as a hash
with `:id` (its root model ID), `:version`, and `:checksum`. Use
`LutamlRs::Record.parse(instance_json).serialize` to round-trip a record in
portable JSON. Parsing runs the generated model's validation and raises
`ArgumentError` for invalid instances.

The build validates the repository's Ruby interop bundle, computes its
canonical checksum, and generates the record type and codecs. Use the Ruby LML
tools to verify other bundle files.

## `Lutaml::Native`

`Lutaml::Native` is the canonical native-engine namespace (`LutamlRs` is kept
unchanged for existing callers).

- `Lutaml::Native.version` — crate version string (`Lutaml::Native::VERSION`).
- `Lutaml::Native.capabilities` — Symbols for the implemented lanes:
  `:kv_hydrate`, `:kv_emit`, plus `:lml_parse`, `:grammar_lens` when the
  extension is built with the optional `grammar` feature. XML lanes are
  intentionally not claimed.
- `Lutaml::Native.register_plan(model_id, format, register,
  context_generation, plan)` — parse/validate a plan graph (JSON String or
  Hash) and return a `Lutaml::Native::PlanHandle`. `format` is one of
  `json`, `yaml`, `toml`, `hash` (XML plans are refused).
- `Lutaml::Native.resolve_plan(model_id, format, register,
  context_generation)` — return the cached `PlanHandle` or `nil`.
- `Lutaml::Native.clear_plans` — clear the registry and return the number of
  retired handles (`plan_cache_size` reports the current size).
- `Lutaml::Native.hydrate_kv(handle, json_string_or_hash)` — hydrate through
  the plan and return nested Ruby Hashes/Arrays/scalars keyed by attribute
  Symbols. Explicit `nil` fields are present (`key => nil`); absent (`skip`)
  fields are omitted. Integers become exact Ruby Integers, Floats Ruby
  Floats (signed zero preserved), Decimal/Rational/temporal values exact
  Strings, and Symbols Ruby Symbols.
- `Lutaml::Native.emit_kv(handle, hash_or_to_hash)` — project the
  attribute-keyed value back to the wire shape, run `Executor::hydrate` then
  `Executor::emit`, and return the wire-direction Ruby Hash (String keys).
  `emit_kv_json(handle, input)` returns the exact JSON text, preserving the
  executor's number spellings and `render_nil` policies.

### Plan keying and handle lifetime

The plan cache lives in `Lutaml::Native`'s Ruby-owned `@plan_cache` Hash,
keyed by `[model_id, format, register, context_generation]`. A root plan is
selected from the graph by matching `model`, `format`, and `register` (with
`model_id` / `model@register` preferred for ambiguous graphs). Clearing the
cache mirrors `GlobalContext.clear_caches`: stale keys no longer resolve and
their handles become collectable; existing handles still hold their immutable
`Arc<PlanEntry>`.

`PlanHandle` is a magnus `TypedData` object (`#[magnus::wrap(...,
free_immediately)]`) holding only a Rust `Arc<PlanEntry>`; it stores no Ruby
`VALUE`, so no mark/compact hook is required and the Ruby Hash owns/roots
every cached handle across `GC.compact`.

### Error classes

Bad input or malformed plans raise `ArgumentError`. Refused plan shapes
(fallback, refusal gates, unsupported rows/formats) raise
`Lutaml::Native::UnsupportedPlanShapeError`; cyclic hydrated models raise
`Lutaml::Native::CyclicModelError`; LML/grammar parse failures raise
`Lutaml::Native::ParseError` and artifact verification/load failures raise
`Lutaml::Native::ArtifactError`. All four inherit from
`Lutaml::Native::Error < StandardError`.

### Grammar feature (optional)

The default build is parsanol-free and compatible with rust-version 1.85.
Build with the optional feature to expose grammar lanes:

```sh
LUTAML_RS_NATIVE_FEATURES=grammar bundle exec rake compile:dev spec
```

With it, `Lutaml::Native` also exposes:

- `verify_artifact(path)` — load/verify a `.parg`, sealed JSON, or packed
  `PARGBIN1` artifact and return its identity Hash (`:source_hash`,
  `:semantics_hash`, `:checksum`, `:grammar_name`, `:version`,
  `:entry_names`, `:packed`).
- `Lutaml::Native::GrammarLens.load(path, entry, templates = {},
  format = nil)` and `load_lens(...)` — a `GrammarLens` handling
  `#parse_and_bind`, `#parse_shape`, `#write`, `#render`, `#derive`, plus
  identity getters. Module shortcuts: `lens_parse_and_bind(path, entry,
  input)`, `lens_write(path, entry, values, templates = {})`, and
  `lens_render(path, entry, input, variant)`.
- `load_lml_artifact(path, entry = nil)` — verify an LML artifact and set the
  default LML parser; returns its identity Hash.
- `parse_lml(source_or_path, artifact_path = nil, entry = nil)` — parse LML
  text or an existing LML file path through the native parser and return
  Ruby Hash/Array values directly; failures raise `ParseError` carrying the
  structured diagnostic (`parse/LML-001`, `parse/LML-002`, ...).

### GVL note

magnus 0.8.4 exposes no safe wrapper around `rb_thread_call_without_gvl`
(the symbol is only available through raw `rb_sys` FFI and is listed as
unwrapped in magnus' FFI coverage). Rather than using unsafe FFI hacks, every
entry point converts Ruby arguments to owned Rust values first, runs the
pure-Rust work (plan projection/hydration/emission, grammar/lens parsing,
LML parsing) through a single `run_pure` helper that never touches a Ruby
`VALUE`, and converts owned results back afterwards. When magnus provides a
safe GVL-release primitive, `run_pure` is the one call site to change.


### Instance graph host bindings

`Lutaml::Native::Graph` and `Lutaml::Native::NodeView` are thin Ruby views over
the shared `lutaml_rs::graph::InstanceGraph` kernel (no model semantics are
reimplemented in the extension):

- `Lutaml::Native::Graph.new(schema)` (also `.from_schema`,
  `.from_snapshot`) accepts a Ruby Hash or JSON String for the schema or
  snapshot wire. `graph.schema_json`, `graph.snapshot_json`, `graph.revision`,
  `graph.root`, `graph.node(id)`, `graph.nodes`, and `graph.node_ids` read
  state.
- `graph.execute_json(request_json)` forwards the shared `GraphRequest` JSON
  protocol and returns the response envelope string. `graph.apply(operation)`
  executes one operation Hash or JSON String.
- Direct methods mirror the kernel operations: `create` (positional or
  options Hash `{parent:, attribute:, name:, namespace_prefix:, index:}`),
  attribute/collection/entry methods, children methods, `link`/`unlink`,
  residue methods, `clear_node`/`remove_node`/`set_root`, path methods,
  `dirty`, `clear_dirty`, and `mutation_log`.
- Selectors accept an attribute id String/Symbol or selector Hash
  (`{"by"=>"id"|"key"|"name", ...}`). Values accept Ruby scalars/Hashes/Arrays,
  `NodeView` handles, or tagged input maps.
- `NodeView` exposes `handle`/`node_id`, `model_id`, `name`,
  `namespace_prefix`, `node`, `attribute`, `set_attribute`, collection/entry
  methods, `children`, `links`, `residue`, and `compile_path`; `==`/`eql?`/
  `hash`/`shares_node?` compare handle identity.
- Kernel failures raise `Lutaml::Native::GraphError` (a
  `Lutaml::Native::Error` subclass) with `code` (Symbol), `node`, `attribute`,
  and `path`.
- `Lutaml::Native.to_neutral` / `.from_neutral` convert Ruby values to and
  from the neutral value map representation.

`ext/ruby/spec/graph_spec.rb` replays the shared
`tests/fixtures/graph/binding_sequence.json` fixture through `execute_json`
and the direct methods and asserts the same responses and snapshot as the
Rust, Python, and Node-WASM tests.

Remaining gap: path lenses address attributes and collection entries only;
children and links are addressed through their explicit operation addresses
and host methods, not dotted path syntax.
