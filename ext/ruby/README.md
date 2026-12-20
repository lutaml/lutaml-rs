# lutaml-rs Ruby bindings

From this directory in a lutaml-rs checkout, run `bundle install` and
`bundle exec rake compile:dev spec`. Building from source uses Rust, Ruby
headers, and the published `lutaml-rs =0.1.4` crate; the generated-bundle
fixture is bundled at `fixtures/ruby_portable_interop.json`, so a standalone
copy of `ext/ruby` builds with `gem build lutaml-rs.gemspec` without the
repository root.

`require "lutaml_rs"` loads the native extension. Use
`LutamlRs.validate_bundle` to report the compiled bundle's identity as a
typed `LutamlRs::BundleIdentity` with `#id` (its root model ID), `#version`,
and `#checksum` accessors (`#to_h` returns the legacy hash shape). Use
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
  `:kv_hydrate`, `:kv_emit`, `:kv_fused`, `:graph`, `:registry`, plus `:lml_parse`,
  `:grammar_lens`, `:constrained_decoding` (grammar feature), and
  `:canonical_equivalence` (canon feature). XML lanes are intentionally not
  claimed. `Lutaml::Native.contract_version` returns the companion contract
  version (`1`).
- `Lutaml::Native.register_plan(model_id, format, register,
  context_generation, plan)` — parse/validate a plan graph (JSON String or
  Hash) and return a `Lutaml::Native::PlanHandle`. `format` is one of
  `json`, `yaml`, `toml`, `hash` (XML plans are refused).
- `Lutaml::Native.resolve_plan(model_id, format, register,
  context_generation)` — return the cached `PlanHandle` or `nil`.
- `Lutaml::Native.clear_plans` — clear the registry and return the number of
  retired handles (`plan_cache_size` reports the current size).
- `Lutaml::Native.hydrate_kv(handle, json_string_or_hash, model_class = nil,
  register = nil)` — hydrate through the plan. With no model class it returns
  a typed `Lutaml::Native::ModelValue` tree: attribute values are readable as
  methods (`value.name`, `value.children`) or through `[attribute]`/`#attribute`,
  nested models are `ModelValue` instances, and `#to_h`/`#to_hash` return the
  legacy attribute-keyed Hash shape (`#==` also accepts that Hash for
  compatibility). Explicit
  `nil` fields are present (`key => nil`); absent (`skip`) fields are
  omitted. Integers become exact Ruby Integers, Floats Ruby Floats (signed
  zero preserved), Decimal becomes `BigDecimal`, Rational becomes `Rational`,
  Date/DateTime/Time builtins become Ruby `Date`/`DateTime`/`Time` values
  (`time_without_date`/`date_with_timezone` stay lexical Strings for round trips),
  Symbols Ruby Symbols, and other builtins (token, URI, duration, binary
  encodings) exact Strings. Input values accept `BigDecimal`, `Rational`,
  Date/DateTime/Time (including YAML Date/Time values parsed by Psych), and
  `Lutaml::Model::Type::Value` wrappers unrolled to their payload;
  non-terminating Rationals and non-finite numeric values raise
  `ArgumentError`.
  Passing a model class (or `model:` / `model_class:`) constructs real Ruby
  model instances: standard classes allocate through `allocate_for_walk`;
  classes overriding `self.new` construct through their real `.new(**attrs)`
  (`#1596`); custom `initialize` runs through the walk seed; frozen children
  opt out of `lutaml_parent`/`lutaml_root` wiring; absent rows respect the
  `using_default?` mark so a present alias spelling is never clobbered
  (`#1603`). `hydrate_models` is the explicit alias and requires a class.
- `Lutaml::Native.emit_kv(handle, hash_or_to_hash_or_instance, format = nil)`
  — project an attribute-keyed Hash / `to_hash` object (or a real Ruby model
  instance) back to the wire shape and return the wire-direction Ruby Hash
  (String keys). Real instances read their attributes through the plan and
  apply the Ruby type serialization seam, including a Hash-type subclass's
  own `serialize` (`#1595`). `emit_kv_json(handle, input, format = nil)`
  returns the exact JSON text, preserving number spellings and `render_nil`
  policies, raising `JSON::GeneratorError` for non-finite Floats and invalid
  UTF-8 (`#1592`); a model graph reaching an instance from itself raises
  `Lutaml::Native::CyclicModelError` (`#1303`). `emit_models` is the alias.
- `Lutaml::Native.emit_model_wire(handle, instance, format = nil,
  explicit_complement_fields = nil)` — fused Ruby wire emission: reads the
  real model instance inside Rust, applies the plan emission and complement
  merge (instance complements and the optional explicit `unknown_fields`
  Hash at every model node), and returns Ruby-format wire values (typed
  numbers/booleans/symbols, temporal casts, frozen shared keys, empty-model
  pruning). `emit_model_json(handle, instance, format = nil,
  explicit_complement_fields = nil)` returns the exact JSON text directly
  without materializing an intermediate Ruby Hash. Both advertise the
  `:kv_fused` capability.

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
  `PARGBIN1` artifact and return its typed `Lutaml::Native::ArtifactIdentity`
  (`source_hash`, `semantics_hash`, `checksum`, `grammar_name`, `version`,
  `entry_names`, `packed?`).
- `Lutaml::Native::GrammarLens.load(path, entry, templates = {},
  format = nil)` and `load_lens(...)` — a `GrammarLens` handling
  `#parse_and_bind`, `#parse_shape`, `#write`, `#render`, `#derive`, plus
  identity getters. Module shortcuts: `lens_parse_and_bind(path, entry,
  input)`, `lens_write(path, entry, values, templates = {})`, and
  `lens_render(path, entry, input, variant)`.
- `load_lml_artifact(path, entry = nil)` — verify an LML artifact and set the
  default LML parser; returns its `Lutaml::Native::ArtifactIdentity`.
- `parse_lml(source_or_path, artifact_path = nil, entry = nil)` — parse LML
  text or an existing LML file path through the native parser and return
  Ruby Hash/Array values directly; failures raise `ParseError` carrying the
  structured diagnostic (`parse/LML-001`, `parse/LML-002`, ...).
- `Lutaml::Native::ConstrainedDecoder.load(path, entry, expected_identity =
  nil)` — grammar-constrained generation over a verified artifact entry
  (optional expected identity Hash with `:source_hash`, `:semantics_hash`,
  and `:checksum`; a stale pin raises `ArtifactError`). The handle exposes
  `descriptor`, `state(prefix)`, `allowed_tokens(prefix, vocabulary)`,
  `generate(vocabulary, cap)`, `generate_from(prefix, vocabulary, cap)`,
  `entry`, `source_hash`, `semantics_hash`, and `identity`. The descriptor
  and states match the shared golden fixture
  `fixtures/grammar/constrained_states.json`.

### Canon feature (optional)

The default build is canon-rs-free. Build with the optional feature to expose
Rust-native canonical equivalence over XML (C14N 1.1), JSON (RFC 8785 JCS),
and YAML:

```sh
LUTAML_RS_NATIVE_FEATURES=canon bundle exec rake compile:dev spec
```

With it, `Lutaml::Native` exposes `canonical_form(format, input)`,
`canonical_digest(format, input)`, `canonical_equivalent(format, first,
second)`, `canonical_equivalent_with_profile(format, first, second, profile)`,
and `canonical_diff(format, first, second, profile = nil)` (a typed
`Lutaml::Native::CanonicalDiff` with `format`, `profile`, `equivalent?`, and
`differences`; `#to_h` keeps the legacy Hash shape), and
`capabilities` includes `:canonical_equivalence`.

### GVL release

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
  `dirty`, `clear_dirty`, and `mutation_log`. Accessor results are typed
  (`Node`, `Slot`, `SlotValue`, `GraphValue`, `Link`, `ResidueToken`,
  `MutationRecord`, `QualifiedName`, `AttributeKey`); each exposes `#to_h`
  with the legacy Hash shape and `#==`/`#inspect`.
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
`fixtures/graph/binding_sequence.json` fixture through `execute_json`
and the direct methods and asserts the same responses and snapshot as the
Rust, Python, and Node-WASM tests.

Remaining gap: path lenses address attributes and collection entries only;
children and links are addressed through their explicit operation addresses
and host methods, not dotted path syntax.
magnus 0.8.4 has no safe wrapper around `rb_thread_call_without_gvl`, so the
extension calls the `rb_sys` FFI directly with a panic-safe `extern "C"`
trampoline over owned Rust data (`WithoutGvl`). Every entry point converts
Ruby arguments to owned Rust values first, funnels the pure-Rust work (plan
projection/hydration/emission, grammar/lens parsing, LML parsing) through
`run_pure`, and converts owned results back afterwards. Nothing reachable
from `run_pure` touches a Ruby `VALUE` while the GVL is released. Host
construction and model-attribute reading run with the GVL held; instances
built during hydration are rooted in a Ruby Array so `GC.stress` and
`GC.compact` stay safe, and panics are caught in the trampoline and resumed
after the GVL returns.

### Deep documents and GC safety

Ruby <-> Rust value conversion (input Hashes/Arrays and scalars, hydrated and
emitted documents, and model instance graphs) uses explicit heap work stacks.
Every Ruby object needed across a work step is held in a Ruby-owned anchor or
result array, so conversion depth is bounded by the heap rather than the Ruby
or Rust call stack and `GC.stress`/`GC.compact` cannot drop or stale an
intermediate object. Conversion is verified at 20,000-level documents both
with and without model classes (the spec suite exercises 5,000 levels), so the
Ruby seam's `MAX_NATIVE_DEPTH` can safely be raised to 20,000.

### Precompiled platform gems

Every supported platform resolves to a precompiled platform gem — the
parsanol/unibuf matrix convention (lutaml/lutaml#1730). `Rakefile` configures
`RbSys::ExtensionTask` cross-compilation for the ten native platforms:
`aarch64-linux`, `aarch64-linux-musl`, `aarch64-mingw-ucrt`, `arm-linux`,
`arm-linux-musl`, `arm64-darwin`, `x64-mingw-ucrt`, `x86_64-darwin`,
`x86_64-linux` and `x86_64-linux-musl`. `build_mingw32_stub.rb` builds the
lib-only `x64-mingw32` platform stub (the newest x64-mingw32 Ruby is 3.0,
below the gem's Ruby >= 3.2 floor) so the platform matrix on RubyGems is
complete for resolvers. The ten cross-gem targets plus the `x64-mingw32`
stub make 11 platform gems, alongside the source (`ruby`) gem — 12 entries
on RubyGems. A `gem install lutaml-rs` never needs a Rust toolchain on any
published platform.

`.github/workflows/native-gems.yml` carries the parsanol cross-gem pattern:
`oxidize-rb/actions/fetch-ci-data@v1` for the platform matrix,
`oxidize-rb/actions/cross-gem@v1.5.0` in `ext/ruby` (the musl platforms are
built with `RUSTFLAGS=-C target-feature=-crt-static`, exported inside the
build shell), six smoke-install jobs on real runners (Linux x86_64/arm64,
macOS arm64/x86_64, Windows x64/arm64) running
`.github/scripts/test_installed_gem.rb`, the source gem, the x64-mingw32
stub, a SHA-256 `CHECKSUMS` manifest covering every gem, and an idempotent
RubyGems push (a repush of an already-pushed platform gem is skipped). Tag
pushes (`v*`) or a workflow_dispatch run with `publish: true` publish the
checksum-verified gems, authenticating with the repository
`RUBYGEMS_API_TOKEN` secret through
`rubygems/configure-rubygems-credentials` (or a RubyGems OIDC trusted
publisher registered for this workflow and the `release` environment). The
gem version is the owner-selected version in `lutaml-rs.gemspec`; no
credentials or signatures are stored in the repository.

`rake gem:native:any` builds the source gem; `rake checksums` /
`rake gem:native:any:checksum` writes per-gem SHA512 checksum files under
`checksums/`.
