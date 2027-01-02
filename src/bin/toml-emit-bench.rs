//! Benchmark harness for the Ruby-compatible TOML emission paths.
//!
//! Measures warm wall time (min-of-N), allocation count, allocated bytes and
//! peak live allocation for `toml_rt::dump` (buffered `String`) and
//! `toml_rt::dump_to` (streaming `teptris::Writer` into a sink) over
//! deterministic documents that exercise flat rows, streamable section tables,
//! and implicit-parent tables (which buffer for the toml_rb header-omission
//! pass). Every row verifies an FNV-64 digest and byte count against `dump`.
//!
//! ```text
//! cargo run --release --features toml --bin toml-emit-bench
//! ```

#[path = "perf-ledger/alloc.rs"]
mod alloc;

use lutaml_rs::toml_rt::{dump, dump_to};
use std::fmt::Write as _;
use std::hint::black_box;
use std::rc::Rc;
use std::time::Instant;

#[global_allocator]
static GLOBAL_ALLOCATOR: alloc::CountingAllocator = alloc::CountingAllocator;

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

struct CountingSink {
    bytes: u64,
}

impl std::io::Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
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

// Flat document with scalar rows, Ruby Float#inspect spellings, a BigDecimal
// lexeme and an arbitrary-precision integer (large enough to span several
// 16 KiB writer op-buffer flushes).
fn flat_wire() -> String {
    let mut wire = String::from("{");
    for index in 0..2000usize {
        if index > 0 {
            wire.push(',');
        }
        write!(
            wire,
            "\"name{index}\":\"value-{index}-padding-padding-padding-padding\",\"rank{index}\":{index},\"ratio{index}\":1.0e-05"
        )
        .unwrap();
    }
    wire.push_str(",\"decimal\":0.15e1,\"big\":123456789012345678901234567890}");
    wire
}

// Section tables whose parents hold direct scalar keys, so Ruby toml_rb keeps
// every header and the Writer path streams straight to the sink.
fn streamable_nested_wire() -> String {
    let mut wire = String::from("{");
    for index in 0..300usize {
        if index > 0 {
            wire.push(',');
        }
        write!(
            wire,
            "\"section{index}\":{{\"title\":\"section {index}\",\"rank\":{index},\"decimal\":0.15e1}}"
        )
        .unwrap();
    }
    wire.push('}');
    wire
}

// Nested tables without direct scalar keys: Ruby toml_rb omits their implicit
// parent headers, so emission buffers for the header-removal text pass.
fn implicit_parent_wire() -> String {
    let mut wire = String::from("{");
    for index in 0..60usize {
        if index > 0 {
            wire.push(',');
        }
        write!(
            wire,
            "\"group{index}\":{{\"child{}\":{{\"leaf\":{{\"name\":\"A\"}}}}}}",
            index
        )
        .unwrap();
        for inner in 0..20usize {
            write!(
                wire,
                ",\"g{index}_{inner}\":{{\"path\":{{\"name\":\"value-{inner}\"}}}}"
            )
            .unwrap();
        }
    }
    wire.push('}');
    wire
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
                    "toml-emit-bench [--iterations N] [--warmup N]\n\nRuns the Ruby toml_rb-compatible TOML emission paths\n(toml_rt::dump and streaming toml_rt::dump_to over teptris Writer)."
                );
                std::process::exit(0);
            }
            other => panic!("unknown option: {other}"),
        }
    }
    options
}

fn workloads(items: Vec<(&'static str, Rc<String>)>) -> Vec<Bench> {
    let mut benches = Vec::new();
    for (label, wire) in items {
        let id = format!("TomlEmitBench::{label}@default");
        let string_name = match label {
            "flat" => "dump.flat_string",
            "streamable" => "dump.streamable_nested_string",
            _ => "dump.implicit_parents_string",
        };
        {
            let run_wire = Rc::clone(&wire);
            let run_id = id.clone();
            let verify_wire = Rc::clone(&wire);
            let verify_id = id.clone();
            benches.push(Bench {
                name: string_name,
                run: Box::new(move || {
                    black_box(dump(&run_wire, &run_id).expect("toml dump"));
                }),
                verify: Box::new(move || {
                    let output = dump(&verify_wire, &verify_id).expect("toml dump");
                    let digest = tagged_digest(output.as_bytes());
                    (digest, output.len() as u64)
                }),
            });
        }
        {
            let sink_name = match label {
                "flat" => "dump_to.flat_sink",
                "streamable" => "dump_to.streamable_nested_sink",
                _ => "dump_to.implicit_parents_sink",
            };
            let run_wire = Rc::clone(&wire);
            let run_id = id.clone();
            let verify_wire = Rc::clone(&wire);
            let verify_id = id.clone();
            benches.push(Bench {
                name: sink_name,
                run: Box::new(move || {
                    let sink = dump_to(&run_wire, &run_id, CountingSink { bytes: 0 })
                        .expect("toml dump_to");
                    black_box(sink.bytes);
                }),
                verify: Box::new(move || {
                    let sink = dump_to(&verify_wire, &verify_id, CountingSink { bytes: 0 })
                        .expect("toml dump_to");
                    let expected = dump(&verify_wire, &verify_id).expect("toml dump");
                    assert_eq!(
                        sink.bytes,
                        expected.len() as u64,
                        "{label}: dump_to byte count differs from dump"
                    );
                    let digest = tagged_digest(expected.as_bytes());
                    (digest, sink.bytes)
                }),
            });
        }
    }
    benches
}

fn main() {
    let options = parse_args();
    let items = vec![
        ("flat", Rc::new(flat_wire())),
        ("streamable", Rc::new(streamable_nested_wire())),
        ("implicit", Rc::new(implicit_parent_wire())),
    ];
    println!(
        "toml-emit-bench: teptris 0.4.13 (iterations={}, warmup={})",
        options.iterations, options.warmup
    );
    for (label, wire) in &items {
        println!("fixture {label}: {} bytes", wire.len());
    }
    let mut rows = Vec::new();
    for bench in workloads(items) {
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
        "{:<40} {:>12} {:>12} {:>11} {:>13} {:>13} {:>9}  digest",
        "workload", "min_ns", "median_ns", "alloc_count", "alloc_bytes", "peak_live", "out_bytes"
    );
    for row in &rows {
        println!(
            "{:<40} {:>12} {:>12} {:>11} {:>13} {:>13} {:>9}  {}",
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
