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

## Build and test

From this directory:

```sh
cargo check
python3 run_tests.py        # cargo build + copy cdylib + pytest
```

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
