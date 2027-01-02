# Model-specific serde JSON codecs

`RustJsonEmitter` implements `JsonCodecEmitter` and emits `json_codecs.rs` with
`read_<RustModelName>_json` and `write_<RustModelName>_json` functions. The consumer
module root exposes sibling `models` (08c), `contracts` (08a) and `values` (08d)
modules. A downstream crate can re-export contracts/values from lutaml-model once
08f wires those public modules. Generated consumers need serde (derive), pinned
serde_json with arbitrary_precision, and the exact-value dependencies. A bundle with a
`hash` attribute also needs serde_json `preserve_order` (lutaml-rs enables it; the
codecs refuse otherwise): its values are neutral JSON read with exact number spellings,
while a number anywhere else still refuses as a non-portable exact boundary.

Readers lower declared aliases and nested model/discriminator mappings into the
static generated structs, preserve absent/null/value, and run model validation.
They do not automatically apply defaults, which would erase absence. Writers
apply declared nil/empty/default render policies and use the first declared alias.
Missing render policies resolve to Ruby's false/omit policy for all three options.
Exact values remain strings; merged 08d helpers validate integer/decimal lexical
boundaries without floating conversion. Model fields remain typed; JSON values
are only temporary input/output buffers. Schema declarations are compiled out.

Canonical rule-level root/child descriptors bind their own `to` collection.
Legacy mapping-level descriptors bind a single unambiguous model collection. `key` names its object key, `value` names the whole object value, and
string/array paths lower nested values. A key-only descriptor preserves the child
model's remaining JSON mappings; additional explicit paths replace them. Ambiguous
collection targets, missing keys, overlapping paths, custom codec bindings without
a callable signature, and keyed discriminator collections reject explicitly.
Root keyed descriptors with ordered-content metadata reject until an envelope is
declared. Ordinary ordered-content token lists round-trip with field mappings.

The focused tests compile and run an actual generated consumer in target/. The
outer Cargo invocation must hold the host memory lock; the child build uses one
worker and shares that lease.

The basic Ruby oracle is pinned from core card 04a revision
`22b74ccc9a22d6f19de629c1d327ec8479128efb` in `oracle/`, with manifest and file
SHA-256 verification. The Rust target explicitly selects `portable-exact-json-v1`:
expected/executed IDs are both `[core-json-portable-exact]`, counts 1/1. Native
Ruby's four declared cases remain accounted under their separate profile; they
are not claimed as Rust passes. Missing profiles/cases, unsupported target
profiles and corrupted bytes fail. Schema identity comes from the immutable 08b
Snapshot, never a hash of its normalized detached Bundle.

This replay covers basic portable JSON only. It makes no XML claim and freezes
no ordered/mixed/polymorphic/keyed oracle expectations affected by 02d. Those
behaviors currently have synthetic generated-consumer tests. The 02d format/rule
extensions are retained by the shared typed contracts and 08b validation. Target
operations without an implementation (unknown policy strings, rule-only
discriminators, polymorphic maps) refuse explicitly instead of dropping metadata.

Model names come directly from `generator::model_names`; normalization is shared
with actual structs, enums and PARG constructors.

## Custom serialization hooks

A json/yaml rule may carry `custom: {to?, from?}` (names only). For a model with hooks the generated
`json_codecs.rs` has a `<Model>Hooks<S>` trait whose methods default to stubs failing with
`custom_serialization`: READ `(model, value, state)` for `from`, WRITE `(model, document, state)` for `to`.
Install handwritten implementations with `read_<Model>_json_with` / `write_<Model>_json_with(.., &hooks, &mut state)`;
`read_<Model>_json` / `write_<Model>_json` use the no-hook stubs. `S` is the explicit store for values that live only in hooks.
A hooked model may only be a root: a model holding one as a member is refused (`unsupported_mapping`).

Readers also expose `read_<Model>_json_with_options(input, options)` and
`read_<Model>_json_ruby_with_options` with `lutaml_rs::json_options::JsonParserOptions`
(`allow_duplicate_key`, `allow_nan` and `max_nesting`, defaulting to Ruby json
3.3 duplicate-key refusal and the 100-container nesting cap; `allow_duplicate_key`
and `max_nesting` are enforced by the generated parser, while `allow_nan` is
not forwarded by Ruby LutaML's adapter). Generated readers enforce
`max_nesting` before serde decoding so Ruby's boundary wins over serde_json's
recursion limit; default readers use the same Ruby 100 cap.
`write_<Model>_yaml_with_options` accepts Ruby Psych representation options:
`indentation`, `line_width`, `canonical` and `header` are wired through yeptris
`EmitOptions` with `psych(true)`, producing Ruby-byte-identical output across
the option matrix including folded blocks, `%YAML 1.1` headers, canonical
documents and explicit literal indentation indicators; invalid Psych option
values refuse with the named `format.yaml.representation-options` clause and
Ruby's message. Models declaring separate `mappings.jsonl`, `mappings.yamls` or
`mappings.hash` mappings get nested override artifacts compiled from that mapping
so the `*_jsonl`, `*_yamls` and `*_hash` entry points honor the declared spelling.
Generated TOML codecs ride teptris 0.4.13 `EmitOptions::toml_rb()` for Ruby
toml_rb basic string/key quoting and `FloatStyle::Ruby` floats, emit
arbitrary-precision integers and finite `BigDecimal#inspect` lexemes through
teptris `Value::RawNumber`, and refuse non-finite BigDecimal and Rational with
`type.decimal.toml-emit`. `write_<Model>_toml_to(model, writer)` and
`lutaml_rs::toml_rt::dump_to` stream the same bytes through teptris `Writer`;
documents whose toml_rb output omits implicit parent tables buffer for the
header-removal pass before writing.
