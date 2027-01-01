//! Benchmark and report for the compact/binary plan wire (lutaml-rs#250).
//!
//! Compares the existing JSON plan graph wire with the compact tagged JSON
//! envelope and the binary CBOR wire on wire size, encode time, decode time,
//! peak live allocation during decode, direct builder construction time, and
//! `PlanCache` registration time. Graph shapes:
//!
//! * the committed `bench/fixtures/expressir_plan.json` graph (11 plans),
//! * the graph compiled from `bench/fixtures/portable_expressir_bundle.json`
//!   when the `generator` feature is enabled,
//! * a synthetic large multi-class graph (`--classes`, default 250) with
//!   scalar, model, child-map, `when_attribute` and polymorphic case rows.
//!
//! Run with:
//!
//! ```text
//! cargo run --release --bin plan-wire-bench -- --iterations 9 --warmup 2
//! ```

#[path = "perf-ledger/alloc.rs"]
mod alloc;

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::plan::{
    binary_available, AbsentAction, KvRow, PlanBuilder, PlanCache, PlanFormat, PlanGraph,
    PlanGraphBuilder, PlanWireFormat, PolymorphicMap, RenderNil,
};
use lutaml_rs::value::Value as DocValue;
use std::collections::BTreeMap;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

#[global_allocator]
static ALLOCATOR: alloc::CountingAllocator = alloc::CountingAllocator;

struct Options {
    iterations: usize,
    warmup: usize,
    classes: usize,
    self_check: bool,
}

fn parse_options() -> Result<Options, String> {
    let mut options = Options {
        iterations: 9,
        warmup: 2,
        classes: 250,
        self_check: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--iterations" => {
                options.iterations = args
                    .next()
                    .ok_or("--iterations requires a value")?
                    .parse()
                    .map_err(|_| "--iterations must be a positive integer")?;
                if options.iterations == 0 {
                    return Err("--iterations must be positive".into());
                }
            }
            "--warmup" => {
                options.warmup = args
                    .next()
                    .ok_or("--warmup requires a value")?
                    .parse()
                    .map_err(|_| "--warmup must be a non-negative integer")?;
            }
            "--classes" => {
                options.classes = args
                    .next()
                    .ok_or("--classes requires a value")?
                    .parse()
                    .map_err(|_| "--classes must be a positive integer")?;
                if options.classes == 0 {
                    return Err("--classes must be positive".into());
                }
            }
            "--self-check" => options.self_check = true,
            "--help" | "-h" => {
                println!(
                    "usage: plan-wire-bench [--iterations N] [--warmup N] [--classes N] [--self-check]"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other:?}; try --help")),
        }
    }
    Ok(options)
}

fn fixture(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read fixture {}: {error}", path.display()))
}

fn expressir_graph() -> PlanGraph {
    PlanGraph::from_json(&fixture("bench/fixtures/expressir_plan.json")).unwrap()
}

#[cfg(feature = "generator")]
fn portable_bundle_graph() -> PlanGraph {
    let declaration = lutaml_rs::portable::PortableDeclaration::load_json(&fixture(
        "bench/fixtures/portable_expressir_bundle.json",
    ))
    .unwrap();
    declaration.plan_graph(PlanFormat::Json).unwrap()
}

fn synthetic_graph(classes: usize) -> PlanGraph {
    let mut builder = PlanGraphBuilder::new();
    for index in 0..classes {
        let id = format!("Core::Model{index}@default");
        let next = format!("Core::Model{}@default", (index + 1) % classes);
        let children = format!("Core::Model{}@default", (index + 2) % classes);
        let labels = format!("Core::Model{}@default", (index + 9) % classes);
        let cases = BTreeMap::from([
            (
                "case0".to_owned(),
                format!("Core::Model{}@default", (index + 1) % classes),
            ),
            (
                "case1".to_owned(),
                format!("Core::Model{}@default", (index + 3) % classes),
            ),
            (
                "case2".to_owned(),
                format!("Core::Model{}@default", (index + 5) % classes),
            ),
            (
                "case3".to_owned(),
                format!("Core::Model{}@default", (index + 11) % classes),
            ),
        ]);
        let polymorphic = PolymorphicMap {
            discriminator: "kind".into(),
            cases,
            fallthrough: Some("Core::Model0@default".into()),
        };
        let mut plan = PlanBuilder::new(
            id.clone(),
            PlanFormat::Json,
            format!("Core::Model{index}"),
            Some("default".into()),
        );
        for attribute in 0..8 {
            let mut row = KvRow::scalar(
                format!("field_{attribute}"),
                format!("field{attribute}"),
                BuiltinType::String,
            )
            .with_collection(attribute % 4 == 3)
            .with_absent_action(if attribute % 3 == 0 {
                AbsentAction::Skip
            } else {
                AbsentAction::Set
            });
            if attribute == 0 {
                row = row.with_default(DocValue::number("9007199254740993"));
            }
            if attribute == 1 {
                row = row
                    .with_render_nil(RenderNil::AsNil)
                    .with_render_default(true);
            }
            plan = plan.row(row);
        }
        for attribute in 2..6 {
            let mut row = KvRow::scalar(
                format!("num_{attribute}"),
                format!("num{attribute}"),
                BuiltinType::Integer,
            );
            if attribute == 3 {
                row = row.with_when_attribute(BTreeMap::from([(
                    "mode".to_owned(),
                    format!("m{attribute}"),
                )]));
            }
            plan = plan.row(row);
        }
        plan = plan
            .row(KvRow::model("next", "next", next))
            .row(
                KvRow::model("children", "children", children)
                    .with_collection(true)
                    .with_polymorphic_map(polymorphic),
            )
            .row(KvRow::child_map("labels", "labels").with_child_plan(labels, "String"));
        builder.add(plan).unwrap();
    }
    builder.build().unwrap()
}

fn min_time_us<R>(iterations: usize, warmup: usize, mut run: impl FnMut() -> R) -> f64 {
    for _ in 0..warmup {
        black_box(run());
    }
    let mut best = f64::MAX;
    for _ in 0..iterations {
        let start = Instant::now();
        black_box(run());
        let elapsed = start.elapsed().as_secs_f64() * 1_000_000.0;
        if elapsed < best {
            best = elapsed;
        }
    }
    best
}

fn peak_stats<R>(run: impl FnOnce() -> R) -> alloc::AllocStats {
    alloc::start();
    let value = run();
    let stats = alloc::stop();
    drop(value);
    stats
}

struct WireSample {
    format: PlanWireFormat,
    bytes: Vec<u8>,
}

impl WireSample {
    fn size(&self) -> usize {
        self.bytes.len()
    }

    fn decode(&self) -> Result<PlanGraph, lutaml_rs::plan::PlanError> {
        PlanGraph::from_wire(&self.bytes)
    }
}

fn samples(graph: &PlanGraph) -> Vec<WireSample> {
    let mut samples = vec![
        WireSample {
            format: PlanWireFormat::Json,
            bytes: graph.to_wire(PlanWireFormat::Json).unwrap(),
        },
        WireSample {
            format: PlanWireFormat::CompactJson,
            bytes: graph.to_wire(PlanWireFormat::CompactJson).unwrap(),
        },
    ];
    if binary_available() {
        samples.push(WireSample {
            format: PlanWireFormat::Binary,
            bytes: graph.to_wire(PlanWireFormat::Binary).unwrap(),
        });
    }
    samples
}

fn report_graph(options: &Options, name: &str, graph: &PlanGraph) {
    let samples = samples(graph);
    let json_size = samples[0].size();
    println!();
    println!(
        "{name}: {} plans, {} rows",
        graph.plans.len(),
        graph
            .plans
            .values()
            .map(|plan| {
                plan.kv_rows().map(<[_]>::len).unwrap_or(0)
                    + plan.xml_rows().map(<[_]>::len).unwrap_or(0)
            })
            .sum::<usize>()
    );
    println!(
        "{:<16} {:>10} {:>7} {:>11} {:>11} {:>13} {:>12}",
        "format", "bytes", "ratio", "encode_us", "decode_us", "peak_live", "alloc_bytes"
    );
    for sample in &samples {
        assert_eq!(
            sample.decode().unwrap(),
            *graph,
            "{name} {} round-trip mismatch",
            sample.format
        );
        let encode_us = min_time_us(options.iterations, options.warmup, || {
            graph.to_wire(sample.format).unwrap()
        });
        let decode_us = min_time_us(options.iterations, options.warmup, || {
            sample.decode().unwrap()
        });
        let stats = peak_stats(|| sample.decode().unwrap());
        println!(
            "{:<16} {:>10} {:>6.2}x {:>11.2} {:>11.2} {:>13} {:>12}",
            sample.format.as_str(),
            sample.size(),
            sample.size() as f64 / json_size as f64,
            encode_us,
            decode_us,
            stats.peak_live_bytes,
            stats.alloc_bytes
        );
    }
    // Cache registration cost (decode + insert under a key).
    let cache = PlanCache::new();
    for sample in &samples {
        let key = format!("{}:{}", name, sample.format.as_str());
        let register_us = min_time_us(options.iterations, options.warmup, || {
            cache.clear();
            cache.register_wire(key.clone(), &sample.bytes).unwrap()
        });
        let registered = cache.get(&key).unwrap();
        assert_eq!(*registered, *graph);
        let warm_get_us = min_time_us(options.iterations, options.warmup, || {
            cache.get(&key).unwrap()
        });
        println!(
            "{:<16} register_us={:>11.2} warm_get_us={:>8.2}",
            sample.format.as_str(),
            register_us,
            warm_get_us
        );
    }
}

fn self_check(options: &Options) -> Result<(), String> {
    let graph = expressir_graph();
    graph.validate().map_err(|error| error.to_string())?;
    let samples = samples(&graph);
    for sample in &samples {
        let decoded = sample.decode().map_err(|error| error.to_string())?;
        if decoded != graph {
            return Err(format!("{} wire round-trip mismatch", sample.format));
        }
        let again = match sample.format {
            PlanWireFormat::Json => graph.to_json().unwrap().into_bytes(),
            PlanWireFormat::CompactJson => graph.to_compact_json_bytes().unwrap(),
            PlanWireFormat::Binary => graph.to_binary().map_err(|error| error.to_string())?,
        };
        if again != sample.bytes {
            return Err(format!(
                "{} wire encoding is not deterministic",
                sample.format
            ));
        }
    }
    if samples[1].size() >= samples[0].size() {
        return Err("compact JSON wire is not smaller than the JSON wire".into());
    }
    if let Some(binary) = samples
        .iter()
        .find(|sample| sample.format == PlanWireFormat::Binary)
    {
        if binary.size() >= samples[1].size() {
            return Err("binary wire is not smaller than the compact JSON wire".into());
        }
    }
    let synthetic = synthetic_graph(8);
    synthetic.validate().map_err(|error| error.to_string())?;
    let rebuilt = synthetic_graph(8);
    if rebuilt != synthetic {
        return Err("direct builder output is not deterministic".into());
    }
    let _ = options;
    println!("self-check ok");
    Ok(())
}

fn main() {
    let options = match parse_options() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("plan-wire-bench: {message}");
            std::process::exit(2);
        }
    };
    if options.self_check {
        if let Err(message) = self_check(&options) {
            eprintln!("plan-wire-bench self-check failed: {message}");
            std::process::exit(1);
        }
        return;
    }

    let expressir = expressir_graph();
    report_graph(&options, "expressir", &expressir);

    #[cfg(feature = "generator")]
    {
        let bundle = portable_bundle_graph();
        report_graph(&options, "portable-bundle", &bundle);
    }

    let large = synthetic_graph(options.classes);
    report_graph(&options, "synthetic-large", &large);

    // Direct builder cost on the large shape: build the graph from typed rows
    // (no wire round-trip).
    let build_us = min_time_us(options.iterations, options.warmup, || {
        synthetic_graph(options.classes)
    });
    let build_peak = peak_stats(|| synthetic_graph(options.classes));
    println!();
    println!(
        "direct builder: classes={} build_us={:.2} peak_live_bytes={} alloc_bytes={} alloc_count={}",
        options.classes,
        build_us,
        build_peak.peak_live_bytes,
        build_peak.alloc_bytes,
        build_peak.alloc_count
    );
    println!(
        "binary wire available: {}",
        if binary_available() { "yes" } else { "no" }
    );
}
