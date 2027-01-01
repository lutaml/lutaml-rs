# Performance benchmark ledger

This directory holds the SOTA 2027 performance ledger for the Rust engine:
a repeatable harness over the real plan-executor, portable-runtime and
LML-runtime code paths, committed machine-readable baselines, documented
budgets, and a CI gate that fails on regressions.

The ledger is deliberately narrow and honest about what it measures. It
covers the native Rust crate's default feature lane and the optional `xml`
feature lane. Python/Ruby/WASM bindings, WASM bundle size, GIL release and
delta-put streaming are not measured here (see "Remaining gaps").

The bounded-memory streaming path (issue #197) has its own report command,
`cargo run --release --bin stream-report` (source in
`src/bin/stream-report.rs`), which checks batch parity and a configured peak
live-allocation ceiling for JSONL, YAMLS and XML record streams. The XML row
reads the generated fixture incrementally through the chunk-feed SAX reader,
so the whole document never exists in memory on the streaming path. It reuses
the counting allocator in `src/bin/perf-ledger/alloc.rs` and, with
`--streaming-only`, the process peak RSS probe in
`src/bin/perf-ledger/rss.rs` against `--rss-cap-bytes`; `--xml-file FILE`
profiles a real XML document through the plan-free event stream and reports
event/element counts, maximum depth, peak event payload, wall time, peak live
bytes and peak RSS. See `docs/streaming.adoc` for the supported shapes, bounds
and report options.

## Layout

| Path | Purpose |
| --- | --- |
| `bench/fixtures/` | Committed deterministic fixtures (expressir-shaped KV document, compiled plan graph, XML companion, portable declaration bundle, generated LML model) |
| `bench/scripts/gen_expressir_fixture.py` | Deterministic fixture generator; `--check` verifies the committed bytes |
| `bench/scripts/compare_ledger.py` | Baseline-vs-current budget gate (exit 0 pass, 1 gate failure, 2 bad input) |
| `bench/scripts/test_compare_ledger.py` | Unit tests for the comparison logic and CLI exit codes |
| `bench/budgets.json` | Documented thresholds and absolute ceilings |
| `bench/ledger/baseline.json` | Default-lane baseline (`features=["generator"]`) with environment metadata |
| `bench/ledger/baseline-xml.json` | XML-lane baseline (`features=["generator","runtime","xml"]`) with environment metadata |

The harness is the `perf-ledger` binary in `src/bin/perf-ledger/` (built with
the default `generator` feature; no new dependencies were added).

## Workloads

Each workload record has `unit: "operation"` and exercises a real API path.

| Workload | Lane | Path exercised |
| --- | --- | --- |
| `executor.plan_load` | default | `PlanGraph::from_json` over the compiled expressir plan graph |
| `executor.expressir.hydrate` | default | `Executor::hydrate` over the 325 KiB expressir-shaped KV document |
| `executor.expressir.emit` | default | `Executor::emit` of the hydrated document |
| `executor.expressir.roundtrip` | default | `Executor::hydrate` followed by `Executor::emit` |
| `portable.declaration_load` | default | `PortableDeclaration::load_json` over the portable expressir bundle |
| `portable.runtime_new` | default | `PortableRuntime::new` (materialize + compile JSON/YAML/TOML KV plan graphs) |
| `portable.hydrate` | default | `PortableRuntime::hydrate_json` over the same 325 KiB document |
| `portable.emit` | default | `PortableRuntime::emit_json` |
| `portable.roundtrip` | default | `PortableRuntime::round_trip_json` |
| `lml.parse` | default | `parse_lml` over the generated LML model document |
| `lml.runtime_load` | default | `LmlRuntime::from_lml` (parse + compile model view) |
| `lml.hydrate_all` | default | `LmlRuntime::hydrate_all` over the generated instances |
| `lml.transfer_json` | default | `LmlRuntime::to_json` transfer serialization |
| `lml.transfer_xml` | default | `LmlRuntime::to_xml` transfer serialization |
| `lml.transfer_xml_parse` | default | `lml::from_xml` decoding of the generated transfer XML |
| `xml.moxml.parse_walk` | xml | `moxml_binding::parse` + `XmlElement` walk over the expressir XML fixture |
| `xml.moxml.build_to_xml` | xml | `moxml_binding::to_xml` (`Document::build` + serialize) from `ElementSpec` |

Every workload verifies its result before timing (and in `--self-check`):
node/field counts, round-trip equality against the fixture document, model
class/enum/instance counts, or XML element counts. The ledger records an
`output_sha256` digest of that verified output; the gate fails on digest
drift even if timing improves.

### Fixtures

`bench/scripts/gen_expressir_fixture.py` regenerates every fixture
deterministically from fixed formulas (no external data, no randomness, no
absolute paths):

- `expressir_kv.json` (325,203 bytes): an `Expressir::Model::Repository`-shaped
  document (`schemas` -> `entities`/`types`/`functions`/`procedures`/`rules`/
  `subtypeConstraints`/`constants`, camelCase wire keys) with 16 schemas,
  384 entities, 3,072 attributes, 4,657 model instances. Optional `version`
  and `parameters` fields are present in some records and absent in others.
- `expressir_plan.json` (7,580 bytes): the 11-plan compiled KV `PlanGraph`
  wire matching that document; 25 scalar/model rows in total.
- `expressir_kv.xml` (441,597 bytes): the same repository shape as XML for
  the `xml` feature lane.
- `portable_expressir_bundle.json` (18,121 bytes): the portable declaration
  bundle for the same 11 models with JSON mapping rules.
- `lml_models.lml` (16,976 bytes): 32 classes x 6 attributes, 8 enums and
  96 instances for the LML runtime/transfer paths.

Run `python3 bench/scripts/gen_expressir_fixture.py --check` to verify the
committed fixtures still match the generator byte-for-byte.

### Metrics

- `wall_ns_min` — the primary metric: minimum warm wall time across
  `--iterations` samples (default 9; `--warmup` default 2), measured with
  `std::time::Instant` per operation. `wall_ns_median`, `wall_ns_mean` and
  `wall_ns_max` are recorded for diagnostics only.
- `alloc_count` — number of global allocator calls during one operation,
  counted by a std-only `GlobalAlloc` wrapper in the harness. Counting is
  disabled during timed samples (one relaxed atomic load per allocation) and
  enabled for one dedicated pass per workload.
- `alloc_bytes` — cumulative requested bytes for those allocations.
- `peak_live_bytes` — maximum net live-byte delta observed from a zero
  baseline at the start of the counted pass (allocations minus deallocations
  during the operation).
- `output_sha256` — SHA-256 of the verified workload output.
- `fixtures` — relative path, byte length and SHA-256 for each fixture the
  lane consumed; no absolute paths are written.
- `environment` — `os`, `arch`, `family`, `cpu_model`, `cpu_count`, `rustc`
  (active toolchain at run time), `cargo_profile`, enabled `features` and the
  `git_revision` recorded when the ledger was generated.

Allocation counts, allocation bytes and peak live bytes are deterministic for
a fixed binary and fixture; wall time is hardware- and load-dependent, hence
min-of-N and the budget rules below.

## Budgets and the CI gate

`bench/budgets.json` (`schema: lutaml-rs-perf-budgets-v1`) defines:

- `defaults`: `wall_ratio` 1.25, `wall_ratio_cross_machine_multiplier` 4.0,
  `alloc_ratio` 1.05, `alloc_bytes_ratio` 1.05, `peak_ratio` 1.10,
  `require_digest` true.
- `min_iterations`: 9. A current ledger with fewer samples is rejected.
- `workloads`: per-workload overrides (`wall_ratio`, absolute `max_wall_ns`,
  `max_alloc_count`, `max_alloc_bytes`, `max_peak_bytes`). Small or noisy
  workloads (`executor.plan_load`, `lml.hydrate_all`, `lml.transfer_json`,
  `lml.transfer_xml_parse`) loosen only their relative wall ratio; the XML
  workloads have explicit absolute ceilings.

`bench/scripts/compare_ledger.py` applies four gate layers per workload:

1. **Deterministic allocation gates** — `alloc_count`, `alloc_bytes` and
   `peak_live_bytes` must stay within their ratio (and absolute ceiling).
   These are exact across machines and are never widened.
2. **Wall-time ratio gate** — `current.wall_ns_min / baseline.wall_ns_min`
   must be within `wall_ratio`; when the environment signature (`os`, `arch`,
   `cpu_model`, `cargo_profile`, `rustc`, sorted `features`) differs from the
   baseline, the wall ratio is multiplied by
   `wall_ratio_cross_machine_multiplier` (default 4.0) so the owner-machine
   baseline can gate CI runners without hiding regressions in the
   deterministic metrics. A feature-set mismatch between baseline and current
   is always a failure (no accidental lane switching).
3. **Absolute ceilings** — `max_wall_ns`, `max_alloc_count`,
   `max_alloc_bytes`, `max_peak_bytes` from `budgets.json` act as catastrophe
   safety nets.
4. **Digest equality** — `output_sha256` must match the baseline.

A workload present in the baseline but missing from the current run fails; a
current-only workload is reported as `[WARN]` (unbaselined) rather than
silently ignored.

Exit codes: `0` all gates passed, `1` a gate failed, `2` malformed
input/arguments. The comparison report also carries per-check details as JSON
(`--format json`, optional `--out FILE`).

### CI workflow

`.github/workflows/performance.yml` runs three jobs, all read-only
(`permissions: contents: read`):

- `ledger-logic`: runs the Python comparison unit tests and
  `gen_expressir_fixture.py --check`.
- `perf-ledger`: installs pinned Rust 1.85.0, builds
  `cargo build --locked --release --bin perf-ledger`, runs
  `--self-check`, runs the min-of-9 benchmark (`--iterations 9 --warmup 2`),
  and gates it against `bench/ledger/baseline.json` with `bench/budgets.json`.
- `perf-ledger-xml`: installs pinned Rust 1.99.1 (matching the conformance
  XML lane, because the pinned moxml-rs revision needs a newer compiler),
  builds `--features xml`, self-checks, and gates against
  `bench/ledger/baseline-xml.json`.

There is no environment-variable lane switch: the default lane builds the
default feature set, the XML lane explicitly passes `--features xml`, and the
gate rejects a feature-set mismatch.

### Recorded baseline

`bench/ledger/baseline.json` was recorded on 2026-12-21 on an Apple M1 Max
(10 cores), macOS arm64, `rustc 1.85.0`, release profile, features
`["generator"]` (`git_revision` `87ba62a`). `bench/ledger/baseline-xml.json`
was recorded on the same machine with `rustc 1.99.1` and features
`["generator", "runtime", "xml"]` (`git_revision` `cf53d56`; originally
`bca658a`). Exact CPU counts, fixture digests and all metrics are in the
ledger JSON. The default-lane refresh updated the deterministic allocation
counts and timings recorded after `PortableRuntime::new` began compiling the
Hash plan graph alongside the JSON, YAML, TOML and XML graphs. The XML-lane
refresh records the Ruby-default XML layout: `xml.moxml.build_to_xml` now
serializes element-only content indented by two spaces, so its output digest
and allocation record moved with the larger output. The moxml 0.1.19
refresh re-recorded only the two workloads whose metrics moved with the new
moxml build: `xml.moxml.build_to_xml` (allocations 62,660 → 68,392,
allocation bytes 10,354,672 → 11,278,031) and `xml.moxml.parse_walk`
(allocations 184,839 → 205,860, allocation bytes 20,598,950 → 23,128,347);
the other workloads' allocation counts and output digests are unchanged and
keep their prior records.

## Running and refreshing the ledger

Build and run the harness from the repository root:

```sh
cargo build --locked --release --bin perf-ledger
./target/release/perf-ledger --self-check
./target/release/perf-ledger --iterations 9 --warmup 2 --format table --out target/perf/current.json
python3 bench/scripts/compare_ledger.py \
  --baseline bench/ledger/baseline.json \
  --current target/perf/current.json \
  --budgets bench/budgets.json
```

XML lane:

```sh
cargo build --locked --release --features xml --bin perf-ledger
./target/release/perf-ledger --self-check
./target/release/perf-ledger --iterations 9 --warmup 2 --format table --out target/perf/current-xml.json
python3 bench/scripts/compare_ledger.py \
  --baseline bench/ledger/baseline-xml.json \
  --current target/perf/current-xml.json \
  --budgets bench/budgets.json
```

Unit tests:

```sh
python3 -m unittest discover -s bench/scripts -p 'test_*.py' -v
cargo test --locked --test perf_ledger
```

**Ledger refresh is an owner-reviewed pull request, never automatic.** CI
only reads the committed ledger and budget files; it never writes or commits
them. To refresh after an intentional performance change:

1. Rebuild the release harness with the lane's pinned toolchain on a quiet
   machine.
2. Regenerate the lane's ledger JSON into `bench/ledger/` (e.g.
   `--out bench/ledger/baseline.json` or `baseline-xml.json`) and confirm
   `--self-check` passes.
3. If fixtures changed, regenerate them with
   `python3 bench/scripts/gen_expressir_fixture.py` and review the diff; do
   not hand-edit generated fixtures.
4. Adjust `bench/budgets.json` only with justification in the PR. Run the
   gate against the refreshed baseline and run the Python unit tests.
5. Review the ledger diff together with the source change and commit it in an
   owner-approved PR.

## JSON option benchmark (`json-option-bench`)

`src/bin/json-option-bench.rs` prices the Ruby-compatible JSON option paths
(`JsonParserOptions::parse`, `parse_neutral`, and `JsonGeneratorOptions::generate`
for default, pretty, ascii/script-safe and sorted options) over
`bench/fixtures/expressir_kv.json` (325,203 bytes). Every workload records
min-of-N wall time, median wall time, allocation count, allocation bytes, peak
live bytes and an FNV-64 output digest; the digest and output size are checked
between the verification pass and the counted pass.

Built with default features the option paths run on the host implementation;
built with `yaml` plus `yeptris/vendored` (or `YEPTRIS_LIB_PATH`) generation
rides yeptris 0.6.131 `json::GenerateOptions` and `JsonParserOptions::parse`
rides `json::ParseOptions`:

```sh
cargo build --locked --release --bin json-option-bench
./target/release/json-option-bench --iterations 15 --warmup 3
cargo build --locked --release --features "yaml,yeptris/vendored" --bin json-option-bench
./target/release/json-option-bench --iterations 15 --warmup 3
```

`parse_neutral` stays on the host exact parser in both builds — the neutral
store keeps lexical number spellings and arbitrary-precision integers that the
engine's typed `Value` cannot carry — so it is the control row. On the engine
build the generation rows use fewer allocations and lower wall time because
the engine writer avoids the host writer's per-string `Vec<char>` and
copy-on-append growth; the one-pass owned `yeptris::Value` conversion costs
higher allocation bytes and peak live bytes on those rows. The serde parse
rows convert the engine tree into `serde_json::Value` by move and lower
allocation bytes and peak live bytes as well.

Representative release comparison (macOS arm64, `rustc 1.85.0`, iterations 15,
warmup 3; `origin/main` host implementation vs this branch with
`--features "yaml,yeptris/vendored"`; every row's output digest is identical):

| workload | min ns (before → after) | alloc_count (before → after) | alloc_bytes (before → after) | peak_live (before → after) |
| --- | --- | --- | --- | --- |
| `parse.options.strict` | 1,871,917 → 1,580,375 | 37,674 → 26,652 | 3,535,624 → 2,046,288 | 3,438,240 → 1,220,616 |
| `parse.options.allow_duplicate_key` | 1,795,583 → 1,519,416 | 37,674 → 26,652 | 3,535,624 → 2,046,288 | 3,438,240 → 1,220,616 |
| `parse.options.neutral` (control, host in both) | 878,500 → 856,666 | 16,718 → 16,718 | 1,424,680 → 1,424,680 | 1,346,024 → 1,346,024 |
| `generate.options.default` | 899,709 → 818,792 | 25,826 → 21,352 | 1,228,840 → 2,095,292 | 131,472 → 1,599,292 |
| `generate.options.pretty` | 1,115,375 → 1,038,042 | 25,832 → 21,362 | 2,015,277 → 2,881,734 | 524,693 → 1,992,518 |
| `generate.options.ascii_script_safe` | 923,500 → 815,125 | 25,826 → 21,352 | 1,228,840 → 2,095,292 | 131,472 → 1,599,292 |
| `generate.options.sort_keys` | 935,959 → 779,041 | 25,826 → 21,352 | 1,228,840 → 2,095,292 | 131,472 → 1,599,292 |

The default-feature host build also improves the serde parse rows after the
move-based conversion (27,086 allocations and 1,404,000 ns for
`parse.options.strict`), while its generation rows are unchanged. The same
option bytes and digests are asserted by `tests/json_generator_options.rs` and
`tests/json_parser_options.rs` against the Ruby 3.3.2 fixtures.

## TOML emission benchmark (`toml-emit-bench`)

`src/bin/toml-emit-bench.rs` prices the Ruby toml_rb-compatible TOML emission
paths through teptris 0.4.13: `toml_rt::dump` (buffered `String`) and
`toml_rt::dump_to` (streaming `teptris::Writer` with
`EmitOptions::toml_rb()`), over deterministic in-memory wire documents:

* `flat`: 2,000 scalar rows (strings, integers, Ruby `Float#inspect` ratios)
  plus a BigDecimal lexeme and an arbitrary-precision integer;
* `streamable`: 300 section tables whose parents hold direct scalar keys, so
  no implicit parent header removal is needed and `dump_to` streams straight
  to the sink;
* `implicit`: nested tables without direct scalar keys, matching Ruby
  toml_rb's omitted implicit parent headers, which buffer for the
  header-removal text pass before writing.

Every row verifies an FNV-64 digest and byte count against `dump`; the
workloads record min-of-N wall time, median wall time, allocation count,
allocation bytes and peak live bytes:

```sh
cargo run --locked --release --features toml --bin toml-emit-bench -- --iterations 15 --warmup 3
```

The `dump_to` rows write to a counting sink, so their allocation figures show
the streaming writer's op-buffer and engine allocation cost without retaining
the output string.

## Remaining gaps

- Python/Ruby/WASM bindings, WASM bundle size, binding overhead and Python
  GIL-release efficiency (tracked by the issue) are not part of this harness.
- The plan executor has only KV rows today; the XML lane measures the moxml
  binding parse/walk and build/serialize surfaces plus the LML XML transfer,
  not a native XML plan executor (the plan XML row vocabulary is still
  compile/gate-only).
- Expressir here is a synthetic expressir-shaped fixture, not a vendored
  real EXPRESS corpus; the five dependent corpora are not committed.
- Peak memory in the ledger is the counting allocator's net live-byte delta,
  not OS RSS; `stream-report --streaming-only` measures the process peak RSS
  against `--rss-cap-bytes` separately for the streaming benchmark.
- Wall time on a different machine is protected by the documented
  cross-machine multiplier; refreshing a CI-native baseline remains an
  owner decision.
