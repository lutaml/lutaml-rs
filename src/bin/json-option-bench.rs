//! Benchmark harness for the Ruby-compatible JSON option paths
//! (`JsonParserOptions` / `JsonGeneratorOptions`).
//!
//! Measures warm wall time (min-of-N), allocation count, allocated bytes and
//! peak live allocation over the committed expressir-shaped JSON fixture.
//! Built with default features the options run on the crate's host fallback
//! implementation; built with `--features yaml` (plus `yeptris/vendored` or
//! `YEPTRIS_LIB_PATH`) they ride `yeptris::json::ParseOptions` /
//! `GenerateOptions`. Running both builds yields the option-path comparison.
//!
//! ```text
//! cargo run --release --bin json-option-bench
//! cargo run --release --features "yaml,yeptris/vendored" --bin json-option-bench
//! ```

#[path = "perf-ledger/alloc.rs"]
mod alloc;

use lutaml_rs::json_options::{JsonGeneratorOptions, JsonParserOptions};
use serde_json::Value;
use std::hint::black_box;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

#[global_allocator]
static GLOBAL_ALLOCATOR: alloc::CountingAllocator = alloc::CountingAllocator;

const FIXTURE: &str = "bench/fixtures/expressir_kv.json";
const DEFAULT_ITERATIONS: usize = 15;
const DEFAULT_WARMUP: usize = 2;

struct Bench {
    name: &'static str,
    run: Box<dyn Fn()>,
    verify: Box<dyn Fn() -> (String, u64)>,
}

struct Row {
    name: &'static str,
    wall_ns_min: u64,
    wall_ns_median: u64,
    alloc_count: u64,
    alloc_bytes: u64,
    peak_live_bytes: u64,
    digest: String,
    output_bytes: u64,
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn tagged_digest(bytes: &[u8]) -> String {
    format!("fnv64:{:016x}", fnv1a(bytes))
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE)
}

struct Options {
    iterations: usize,
    warmup: usize,
}

fn parse_args() -> Options {
    let mut options = Options {
        iterations: DEFAULT_ITERATIONS,
        warmup: DEFAULT_WARMUP,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--iterations" => {
                let value = args.next().expect("--iterations requires a value");
                options.iterations = value
                    .parse()
                    .expect("iterations must be a positive integer");
                assert!(options.iterations > 0, "--iterations must be at least 1");
            }
            "--warmup" => {
                let value = args.next().expect("--warmup requires a value");
                options.warmup = value
                    .parse()
                    .expect("warmup must be a non-negative integer");
            }
            "-h" | "--help" => {
                println!(
                    "json-option-bench [--iterations N] [--warmup N]\n\nRuns the JSON parser/generator option paths (host fallback when built\nwithout `yaml`, yeptris ParseOptions/GenerateOptions when built with it)."
                );
                std::process::exit(0);
            }
            other => panic!("unknown option: {other}"),
        }
    }
    options
}

fn workloads(text: Rc<String>, value: Rc<Value>) -> Vec<Bench> {
    let mut benches = Vec::new();
    let strict_parse = JsonParserOptions::strict();
    let duplicate_parse = JsonParserOptions::allow_duplicate_keys();
    for (name, options) in [
        ("parse.options.strict", strict_parse.clone()),
        ("parse.options.allow_duplicate_key", duplicate_parse),
    ] {
        let parse_options = options.clone();
        let run_text = Rc::clone(&text);
        benches.push(Bench {
            name,
            run: Box::new(move || {
                black_box(parse_options.parse(&run_text).expect("option parse"));
            }),
            verify: Box::new({
                let options = options.clone();
                let text = Rc::clone(&text);
                move || {
                    let parsed = options.parse(&text).expect("option parse");
                    let output = parsed.to_string();
                    (tagged_digest(output.as_bytes()), output.len() as u64)
                }
            }),
        });
    }
    {
        let parse_options = strict_parse.clone();
        let run_text = Rc::clone(&text);
        benches.push(Bench {
            name: "parse.options.neutral",
            run: Box::new(move || {
                black_box(
                    parse_options
                        .parse_neutral(&run_text)
                        .expect("neutral parse"),
                );
            }),
            verify: Box::new({
                let options = strict_parse;
                let text = Rc::clone(&text);
                move || {
                    let neutral = options.parse_neutral(&text).expect("neutral parse");
                    let output = neutral.to_json();
                    (tagged_digest(output.as_bytes()), output.len() as u64)
                }
            }),
        });
    }
    let default_generate = JsonGeneratorOptions::default();
    let pretty_generate = JsonGeneratorOptions::pretty();
    let escaped_generate = JsonGeneratorOptions {
        ascii_only: true,
        script_safe: true,
        ..JsonGeneratorOptions::default()
    };
    let sorted_generate = JsonGeneratorOptions {
        sort_keys: true,
        ..JsonGeneratorOptions::default()
    };
    for (name, options) in [
        ("generate.options.default", default_generate),
        ("generate.options.pretty", pretty_generate),
        ("generate.options.ascii_script_safe", escaped_generate),
        ("generate.options.sort_keys", sorted_generate),
    ] {
        let run_options = options.clone();
        let run_value = Rc::clone(&value);
        benches.push(Bench {
            name,
            run: Box::new(move || {
                black_box(run_options.generate(&run_value).expect("option generate"));
            }),
            verify: Box::new({
                let value = Rc::clone(&value);
                move || {
                    let output = options.generate(&value).expect("option generate");
                    (tagged_digest(output.as_bytes()), output.len() as u64)
                }
            }),
        });
    }
    benches
}

fn main() {
    let options = parse_args();
    let path = fixture_path();
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    let value: Value = serde_json::from_str(&text).expect("fixture must be valid JSON");
    let engine = if cfg!(feature = "yaml") {
        "yeptris 0.6.131"
    } else {
        "host fallback"
    };
    println!(
        "json-option-bench: {} ({} bytes, iterations={}, warmup={})",
        engine,
        text.len(),
        options.iterations,
        options.warmup
    );
    let text = Rc::new(text);
    let value = Rc::new(value);
    let mut rows = Vec::new();
    for bench in workloads(Rc::clone(&text), Rc::clone(&value)) {
        let (digest_before, output_bytes) = (bench.verify)();
        for _ in 0..options.warmup {
            (bench.run)();
        }
        let mut walls = Vec::with_capacity(options.iterations);
        for _ in 0..options.iterations {
            let start = Instant::now();
            (bench.run)();
            walls.push(start.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        }
        walls.sort_unstable();
        let wall_ns_min = walls[0];
        let wall_ns_median = walls[walls.len() / 2];
        alloc::start();
        (bench.run)();
        let stats = alloc::stop();
        let (digest_after, output_bytes_after) = (bench.verify)();
        assert_eq!(digest_before, digest_after, "{} digest drift", bench.name);
        assert_eq!(
            output_bytes, output_bytes_after,
            "{} size drift",
            bench.name
        );
        rows.push(Row {
            name: bench.name,
            wall_ns_min,
            wall_ns_median,
            alloc_count: stats.alloc_count,
            alloc_bytes: stats.alloc_bytes,
            peak_live_bytes: stats.peak_live_bytes,
            digest: digest_before,
            output_bytes,
        });
    }
    println!(
        "{:<38} {:>12} {:>12} {:>11} {:>13} {:>13} {:>9}  digest",
        "workload", "min_ns", "median_ns", "alloc_count", "alloc_bytes", "peak_live", "out_bytes"
    );
    for row in &rows {
        println!(
            "{:<38} {:>12} {:>12} {:>11} {:>13} {:>13} {:>9}  {}",
            row.name,
            row.wall_ns_min,
            row.wall_ns_median,
            row.alloc_count,
            row.alloc_bytes,
            row.peak_live_bytes,
            row.output_bytes,
            row.digest
        );
    }
}
