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

The executable codec surface covers classes, inheritance, data types, enums,
namespaces, XML and key-value mappings, defaults, collections and scalar
validation. Keyed `map_key`/`map_value` key-value mappings and non-XML
key-value `value_map` rules remain unimplemented in the shared Rust runtime.
