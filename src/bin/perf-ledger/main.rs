//! Repeatable performance ledger harness for the Rust engine paths.
//!
//! Measures warm wall time (min-of-N), allocation counts/bytes and peak live
//! allocation over real executor, portable-runtime and LML-runtime code paths
//! using committed fixtures; emits a machine-readable JSON ledger or a table.

mod alloc;
mod fixtures;
mod ledger;
mod workloads;
#[cfg(feature = "xml")]
mod xml_workloads;

use crate::ledger::{Ledger, RunOptions};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[global_allocator]
static GLOBAL_ALLOCATOR: alloc::CountingAllocator = alloc::CountingAllocator;

const DEFAULT_ITERATIONS: usize = 9;
const DEFAULT_WARMUP: usize = 2;

const HELP: &str = "\
perf-ledger [OPTIONS]

Options:
  --iterations N   timed samples per workload (default 9, min-of-N ledger metric)
  --warmup N       untimed warmup passes per workload (default 2)
  --format table   human-readable table on stdout (default)
  --format json    machine-readable ledger JSON on stdout
  --out FILE       write the ledger JSON to FILE (in addition to stdout output)
  --list           list registered workloads without running them
  --self-check     verify fixtures, workload invariants and allocator counters
  -h, --help       print this help

The harness exits nonzero on a fixture, self-check or serialization failure.
Budget regression gating is done by bench/scripts/compare_ledger.py.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Table,
    Json,
}

struct Options {
    iterations: usize,
    warmup: usize,
    format: OutputFormat,
    out: Option<PathBuf>,
    self_check: bool,
    list: bool,
}

fn parse_args() -> Result<Option<Options>, String> {
    let mut options = Options {
        iterations: DEFAULT_ITERATIONS,
        warmup: DEFAULT_WARMUP,
        format: OutputFormat::Table,
        out: None,
        self_check: false,
        list: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(None);
            }
            "--self-check" => options.self_check = true,
            "--list" => options.list = true,
            "--iterations" => {
                let value = args.next().ok_or("--iterations requires a value")?;
                let parsed = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --iterations value: {value}"))?;
                if parsed == 0 {
                    return Err("--iterations must be at least 1".into());
                }
                options.iterations = parsed;
            }
            "--warmup" => {
                let value = args.next().ok_or("--warmup requires a value")?;
                options.warmup = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --warmup value: {value}"))?;
            }
            "--format" => {
                let value = args.next().ok_or("--format requires a value")?;
                options.format = match value.as_str() {
                    "table" => OutputFormat::Table,
                    "json" => OutputFormat::Json,
                    other => {
                        return Err(format!(
                            "unknown --format {other:?} (expected table or json)"
                        ))
                    }
                };
            }
            "--out" => {
                let value = args.next().ok_or("--out requires a value")?;
                if options.out.is_some() {
                    return Err("duplicate --out".into());
                }
                options.out = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(Some(options))
}

fn self_check() -> Result<(), String> {
    let prepared = workloads::prepare()?;
    if prepared.workloads.is_empty() {
        return Err("no workloads are registered".into());
    }
    if prepared.fixtures.is_empty() {
        return Err("no fixtures are registered".into());
    }
    for workload in &prepared.workloads {
        let first = (workload.verify)()?;
        let second = (workload.verify)()?;
        if first != second {
            return Err(format!(
                "workload {} verification digest is not deterministic",
                workload.name
            ));
        }
        if !first.starts_with("sha256:") || first.len() <= 7 {
            return Err(format!(
                "workload {} returned a malformed output digest",
                workload.name
            ));
        }
        let record = workload.run(1, 0)?;
        if record.wall_ns_min == 0 {
            return Err(format!(
                "workload {} produced a zero wall-time sample",
                workload.name
            ));
        }
        if record.alloc_count == 0 || record.alloc_bytes == 0 || record.peak_live_bytes == 0 {
            return Err(format!(
                "workload {} produced no allocator activity",
                workload.name
            ));
        }
    }

    // The counting allocator itself must observe a known allocation.
    alloc::start();
    let probe = std::hint::black_box(vec![0u8; 4096]);
    let stats = alloc::stop();
    drop(probe);
    if stats.alloc_count < 1 || stats.alloc_bytes < 4096 || stats.peak_live_bytes < 4096 {
        return Err(format!(
            "counting allocator sanity failed: count={} bytes={} peak={}",
            stats.alloc_count, stats.alloc_bytes, stats.peak_live_bytes
        ));
    }

    println!(
        "self-check ok: {} workloads, {} fixtures, allocator counters verified",
        prepared.workloads.len(),
        prepared.fixtures.len()
    );
    Ok(())
}

fn run(options: &Options) -> Result<(), String> {
    let prepared = workloads::prepare()?;
    if options.list {
        for workload in &prepared.workloads {
            println!(
                "{:<10} {:<10} {:<38} {}",
                workload.lane, workload.group, workload.name, workload.description
            );
        }
        return Ok(());
    }
    let mut records = BTreeMap::new();
    for workload in &prepared.workloads {
        let record = workload.run(options.iterations, options.warmup)?;
        if records.insert(workload.name.to_string(), record).is_some() {
            return Err(format!("duplicate workload record {}", workload.name));
        }
    }
    let ledger = Ledger::new(
        RunOptions {
            iterations: options.iterations,
            warmup: options.warmup,
        },
        prepared.fixtures,
        records,
    );
    if let Some(out) = &options.out {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            }
        }
        std::fs::write(out, ledger.to_json_pretty())
            .map_err(|error| format!("cannot write {}: {error}", out.display()))?;
    }
    match options.format {
        OutputFormat::Table => print!("{}", ledger.to_table()),
        OutputFormat::Json => print!("{}", ledger.to_json_pretty()),
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let options = match parse_args() {
        Ok(Some(options)) => options,
        Ok(None) => return std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let result = if options.self_check {
        self_check()
    } else {
        run(&options)
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("perf-ledger: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
