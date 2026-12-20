# lutaml-rs Python bindings

`lutaml` packages the `lutaml-rs` crate as a Python extension module
(`lutaml._lutaml_native`) through `pyo3` and `maturin`. The wheel targets
ABI3 Python 3.9+ (`abi3-py39`).

## Surface

The compiled fixture binding mirrors `ext/ruby`:

- `validate_bundle()` returns the compiled bundle identity as a dict with
  `id`, `version`, and `checksum` (and takes no runtime input).
- `Record.parse(text)` parses and validates a portable-exact-json-v1 record;
  `record.serialize()` writes it back. `from_json` and `to_json` are aliases.

The portable-v2 contract and generator surface from the Rust crate:

- `validate_portable(source, format=None)` validates JSON (default) or YAML
  portable documents and returns `{id, version, checksum}`.
- `write_portable(source, format=None)` validates and returns the pinned
  canonical JSON text.
- `PortableBundle.load(source, format=None)` returns an immutable snapshot
  with `checksum`, `canonical_json`, `id`, `version`, `roots`,
  `verify_checksum`, `write`, and `bundle_json`.
- `model_names`, `generate_models`, and `generate_json_codecs` expose the
  stable model ID/type-name map and the Rust model/JSON-codec generators.
  `bindings` accepts either a dict keyed by value-type ID or the CLI shape
  `{"types": {id: {"rust_type": ..., "codec": ...}}}`.

`import lutaml_rs` is a compatibility alias for `import lutaml`. Both packages
ship `py.typed` and `.pyi` stubs; the native functions and classes carry
docstrings. Rust parse, validation, generation, and serialization run with the
GIL released (`Python.allow_threads`).

With the optional `canon` Cargo feature (`cargo check --features canon`), the
extension also exposes the Rust-native canonical-equivalence surface:
`canonical_form(format, text)`, `canonical_digest(format, text)`,
`canonical_equivalent(format, first, second, profile=None)`, and
`canonical_diff(format, first, second, profile=None)` (JSON comparison
object), for XML (C14N 1.1), JSON (RFC 8785 JCS), and YAML. The functions are
present on the package but raise `ImportError` when the native module was built
without the feature; `capabilities()` reports `"canonical-equivalence"` when it
is compiled in. Default builds remain unchanged.
## Pure-LML runtime

The executable LML model codecs from the Rust crate are exposed as dynamic
Python classes:

- `lutaml.compile(text)` compiles inline LML source text; `lutaml.load(input)`
  loads inline text, a single `.lml`/`.lutaml` file (resolving `require` and
  `include` relative to the file), or a directory of `.lml`/`.lutaml` files.
  Both return a `LmlCompiledModel` mapping class names to generated classes
  (also accessible as attributes, e.g. `model.Item`).
- Generated classes inherit from `lutaml.LmlModel` and carry `attributes`,
  `attribute_names`, `metadata` (including definitions, defaults, collections,
  cardinalities, enum values, patterns, wire names, namespaces and mappings),
  `namespace`, `mappings`, `xml_mappings`, `key_value_mappings`, `enums` and
  `defaults`.
- Each class implements `from_json`/`from_yaml`/`from_toml`/`from_xml`,
  `from_format`, `from_map` and matching instance `to_*` methods backed by the
  Rust `ModelCodec` plans; parsed fields become Python attributes (nested model
  instances become generated child classes). Instances expose `to_dict`,
  `validate` and equality/repr helpers.
- Errors map to native `LutamlError` subclasses: `LmlParseError`,
  `LmlValidationError`, `LmlCastError` and `LmlIoError` (all `ValueError`s).
- The compiled model registry exposes `classes`, `class_metadata`,
  `data_types`, `data_type_metadata`, `enums`, `namespaces`, `metadata`,
  `class_names`, `versions` and `name`.

## Build and test

From this directory:

```sh
cargo check
python3 run_tests.py        # cargo build + copy cdylib + pytest
python3 run_tests.py --features grammar   # also exercise the grammar surface
```

Extra arguments are forwarded to `cargo build` (for example
`--features grammar` or `--features canon`); feature-gated tests skip when the
capability is absent.

With maturin installed (`python3 -m maturin`):

```sh
python3 -m maturin build --out dist
```

`run_tests.py` copies the built cdylib into `python/lutaml/` with the
interpreter extension suffix, runs pytest with `PYTHONPATH=python`, then removes
the copied binary. Generated binaries belong under `target/` or `dist/` and are
ignored.

## Remaining gaps

This branch has no plan executor (`src/plan/`, `src/executor/`), LML document
graph pipeline, or grammar-lens runtime, so `lutaml.load`/`compile` and
dynamic `from_xml`/`to_yaml`/`to_lml` model methods from Card 04 are not
available yet. The extension module and `lutaml` package are additive: plan
execution (hydration/emission over the compiled plan wire) can be exposed as
new functions or classes without changing these names or signatures.

## Grammar lenses and constrained generation (optional `grammar` feature)

Enable the optional `grammar` feature (parsanol pipeline) to expose the
grammar-lens and grammar-constrained generation surface (rung 6; SOTA 2027):

```sh
cargo build --features grammar
# or: maturin build --features grammar
```

The functions mirror the WASM `portable_grammar_*` and Ruby `GrammarLens` /
`ConstrainedDecoder` entry points; artifact arguments are sealed PARG artifact
JSON envelopes and results are JSON text:

- `grammar_values(artifact_json, format, entry, input)` — bound value map JSON.
- `grammar_values_with_bounds(artifact_json, format, entry, input, bounds_json)`
  — as above with explicit security bounds JSON.
- `grammar_render(artifact_json, format, entry, input, variant)` — rendered text.
- `grammar_canonical_sha256(artifact_json, format, entry, input)` —
  `sha256(JCS(bound value tree))`.
- `grammar_constrained_descriptor(artifact_json, entry, expected_identity_json=None)`
  — the constrained-generation descriptor (refuses a stale identity pin).
- `grammar_constrained_state(artifact_json, entry, prefix)` — completion state
  and allowed next characters/terminals.
- `grammar_constrained_allowed_tokens(artifact_json, entry, prefix, vocabulary_json)`.
- `grammar_constrained_generate(artifact_json, entry, prefix, vocabulary_json, cap)`
  — greedy constrained generation (`{"text", "tokens", "complete"}`).

`capabilities()` reports `"grammar"` when the feature is compiled in; the
constrained descriptor/state/allowed-token results match the shared golden
fixture `tests/fixtures/grammar/constrained_states.json` (pinned in the Rust,
Ruby, WASM and Python suites).


## Live instance graph bindings

`lutaml.Graph` and `lutaml.NodeView` are thin host views over
`lutaml_rs::graph::InstanceGraph` (the same names are re-exported by
`lutaml_rs`):

- `Graph(schema)` / `Graph.from_schema(schema)` / `Graph.from_snapshot(text)`
  accept a JSON-compatible mapping or JSON text for the schema/snapshot wire.
- `graph.execute_json(request)` runs the shared `GraphRequest` JSON protocol
  and returns the response envelope JSON string. `graph.apply(operation)` runs
  one operation object directly.
- Direct methods mirror the kernel operations (`create`, `get_attribute`,
  `set_attribute`, `remove_attribute`, `clear_attribute`, `insert`,
  `get_entry`, `set_entry`, `remove_entry`, `move_entry`, `attach_child`,
  `remove_child`, `move_child`, `clear_children`, `link`, `unlink`,
  `clear_links`, `add_residue`, `clear_residue`, `clear_node`, `remove_node`,
  `set_root`, path methods, `dirty`, `clear_dirty`, `mutation_log`).
- Attribute selectors may be an attribute id string or the wire selector map
  (`{"by":"id",...}`, `{"by":"key",...}`, `{"by":"name",...}`). Values accept
  native Python values, `NodeView` handles, or tagged input maps
  (`{"kind":"value"|"node"|"collection"|"null",...}`).
- `NodeView` handle views expose `handle`/`node_id`, `model_id`, `name`,
  `namespace_prefix`, `attribute`, `set_attribute`, collection/entry methods,
  `children`, `links`, `residue`, and `compile_path`.
- Failures raise `GraphError` (a `LutamlError`/`ValueError` subclass) with
  `code`, `node`, `attribute`, and `path` attributes; `execute_json` returns
  structured error envelopes instead.
- `to_neutral` / `from_neutral` convert Python values to and from the neutral
  value map representation.

`ext/python/tests/test_graph.py` replays the shared
`tests/fixtures/graph/binding_sequence.json` fixture through both
`execute_json` and the direct methods and asserts the exact responses and
snapshot matched by the Rust, Ruby, and Node-WASM tests.

Remaining gap: path lenses address attributes and collection entries only;
children and links are reached through their address/method forms rather than
dotted path syntax.
The executable codec surface covers classes, inheritance, data types, enums,
namespaces, XML and key-value mappings, defaults, collections and scalar
validation. Keyed `map_key`/`map_value` key-value mappings and non-XML
key-value `value_map` rules remain unimplemented in the shared Rust runtime.
