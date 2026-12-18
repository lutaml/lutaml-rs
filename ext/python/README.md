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
