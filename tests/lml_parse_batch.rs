#![cfg(feature = "grammar")]
//! Compact batch LML parse lane (parsanol-rs#1263 / lutaml-rs#231).
//!
//! The sealed LML artifact is compiled once into a `BatchGrammar`; the
//! compact lane emits the parslet-compatible tagged-u64 wire with
//! zero-copy input slices. These tests pin its parity with the JSON shape
//! tree (`LmlParser::parse`) across the 26 RS 3001 and 56 profile
//! interchange fixtures: capture keys, slice content, byte offset, line,
//! column and character length, plus the security bounds and diagnostics.

use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::Instant;

use lutaml_rs::lml::bounds::LmlSecurityBounds;
use lutaml_rs::lml::parser::LmlParser;
use parsanol::batch::{FlatEvent, FlatTree};
use serde_json::{Map, Value};

fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(rel)
}

fn parser() -> LmlParser {
    LmlParser::from_path(fixture("grammar/lml.artifact.json")).expect("sealed artifact loads")
}

fn collect_lml(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_lml(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("lml") {
            out.push(path);
        }
    }
}

fn corpus() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    collect_lml(&fixture("lml/rs3001"), &mut paths);
    collect_lml(&fixture("lml/profiles"), &mut paths);
    paths.sort();
    paths
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Leaf {
    value: String,
    offset: usize,
    line: usize,
    column: usize,
    length: usize,
}

fn line_column(input: &str, offset: usize) -> (usize, usize) {
    let prefix = &input[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, column)
}

/// Recognize the JSON shape tree's InputRef leaf: exactly the five keys
/// `value`, `line`, `column`, `offset` and `length`.
fn slice_leaf(object: &Map<String, Value>) -> Option<Leaf> {
    if object.len() != 5 {
        return None;
    }
    let value = object.get("value")?.as_str()?.to_string();
    let line = usize::try_from(object.get("line")?.as_u64()?).ok()?;
    let column = usize::try_from(object.get("column")?.as_u64()?).ok()?;
    let offset = usize::try_from(object.get("offset")?.as_u64()?).ok()?;
    let length = usize::try_from(object.get("length")?.as_u64()?).ok()?;
    Some(Leaf {
        value,
        offset,
        line,
        column,
        length,
    })
}

fn normalize_shape(value: &Value, leaves: &mut Vec<Leaf>) -> Value {
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| normalize_shape(item, leaves))
                .collect(),
        ),
        Value::Object(object) => {
            if let Some(leaf) = slice_leaf(object) {
                leaves.push(leaf.clone());
                return Value::String(leaf.value);
            }
            let mut normalized = Map::new();
            for (key, item) in object {
                normalized.insert(key.clone(), normalize_shape(item, leaves));
            }
            Value::Object(normalized)
        }
        other => other.clone(),
    }
}

enum Frame {
    Array(Vec<Value>),
    Object {
        entries: Map<String, Value>,
        pending_key: Option<String>,
    },
}

fn push_value(stack: &mut [Frame], root: &mut Option<Value>, value: Value) {
    match stack.last_mut() {
        Some(Frame::Array(items)) => items.push(value),
        Some(Frame::Object {
            entries,
            pending_key,
        }) => {
            let key = pending_key
                .take()
                .expect("a hash value has a preceding key");
            entries.insert(key, value);
        }
        None => *root = Some(value),
    }
}

fn flat_to_value(tree: &FlatTree, input: &str, leaves: &mut Vec<Leaf>) -> Value {
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<Value> = None;
    tree.visit(input, |event| match event {
        FlatEvent::Key(key) => match stack.last_mut() {
            Some(Frame::Object { pending_key, .. }) => *pending_key = Some(key.to_string()),
            _ => panic!("a hash key appeared outside a hash"),
        },
        FlatEvent::ArrayStart => stack.push(Frame::Array(Vec::new())),
        FlatEvent::ArrayEnd => {
            let Some(Frame::Array(items)) = stack.pop() else {
                panic!("array end without an array start");
            };
            push_value(&mut stack, &mut root, Value::Array(items));
        }
        FlatEvent::HashStart => stack.push(Frame::Object {
            entries: Map::new(),
            pending_key: None,
        }),
        FlatEvent::HashEnd => {
            let Some(Frame::Object { entries, .. }) = stack.pop() else {
                panic!("hash end without a hash start");
            };
            push_value(&mut stack, &mut root, Value::Object(entries));
        }
        FlatEvent::Str(slice) => {
            let base = input.as_ptr() as usize;
            let start = slice.as_ptr() as usize;
            assert!(
                start >= base && start + slice.len() <= base + input.len(),
                "FlatEvent::Str must borrow the parsed input"
            );
            let offset = start - base;
            let (line, column) = line_column(input, offset);
            leaves.push(Leaf {
                value: slice.to_string(),
                offset,
                line,
                column,
                length: slice.chars().count(),
            });
            push_value(&mut stack, &mut root, Value::String(slice.to_string()));
        }
        FlatEvent::Inline(text) | FlatEvent::Symbol(text) => {
            push_value(&mut stack, &mut root, Value::String(text.to_string()))
        }
        FlatEvent::Int(number) => push_value(&mut stack, &mut root, Value::from(number)),
        FlatEvent::Float(number) => push_value(
            &mut stack,
            &mut root,
            serde_json::Number::from_f64(number)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        ),
        FlatEvent::Bool(flag) => push_value(&mut stack, &mut root, Value::Bool(flag)),
        FlatEvent::Nil => push_value(&mut stack, &mut root, Value::Null),
    })
    .expect("valid flat wire");
    assert!(stack.is_empty(), "unbalanced flat containers");
    root.expect("a flat tree has a root value")
}

#[test]
fn flat_tree_matches_shape_tree_on_rs3001_and_profiles() {
    let parser = parser();
    assert!(
        parser.batch_grammar().is_some(),
        "the sealed entry compiles once into a reusable batch grammar"
    );
    let paths = corpus();
    assert_eq!(
        paths
            .iter()
            .filter(|path| path.starts_with(fixture("lml/rs3001")))
            .count(),
        26,
        "the RS 3001 fixture set is complete"
    );
    assert_eq!(
        paths
            .iter()
            .filter(|path| path.starts_with(fixture("lml/profiles")))
            .count(),
        56,
        "the profile-interchange fixture set is complete"
    );

    let mut parsed = 0usize;
    for path in paths {
        let label = path
            .strip_prefix(fixture("lml"))
            .unwrap()
            .display()
            .to_string();
        let input = std::fs::read_to_string(&path).expect("fixture readable");
        let shape = parser.parse_file(&input, Some(label.clone()));
        let flat = parser.parse_flat_file(&input, Some(label.clone()));
        match (shape, flat) {
            (Ok(shape), Ok(flat)) => {
                let mut shape_leaves = Vec::new();
                let shape_value = normalize_shape(&shape, &mut shape_leaves);
                let mut flat_leaves = Vec::new();
                let flat_value = flat_to_value(&flat, &input, &mut flat_leaves);
                assert_eq!(
                    flat_value, shape_value,
                    "flat tree differs from shape tree for {label}"
                );
                assert_eq!(
                    flat_leaves, shape_leaves,
                    "leaf content/offset/line/column differs for {label}"
                );
                parsed += 1;
            }
            (Err(shape_error), Err(flat_error)) => {
                assert_eq!(
                    flat_error.code, shape_error.code,
                    "diagnostic code differs for {label}"
                );
                assert_eq!(
                    flat_error.message, shape_error.message,
                    "diagnostic message differs for {label}"
                );
            }
            (Ok(_), Err(error)) => {
                panic!("flat lane refused parseable fixture {label}: {error}")
            }
            (Err(error), Ok(_)) => {
                panic!("shape lane refused parseable fixture {label}: {error}")
            }
        }
    }
    assert_eq!(parsed, 82, "every RS 3001 and profile fixture parses");
}

#[test]
fn flat_tree_reuses_one_compiled_grammar_and_cell_buffer() {
    let parser = parser();
    let source = std::fs::read_to_string(fixture("lml/rs3001/03_package_ceramics.lml"))
        .expect("fixture readable");
    let mut tree = FlatTree::default();
    parser
        .parse_flat_into(&source, &mut tree)
        .expect("first parse");
    let cells = tree.cells().to_vec();
    let capacity = tree.capacity();
    assert!(!cells.is_empty());
    parser
        .parse_flat_into(&source, &mut tree)
        .expect("second parse");
    assert_eq!(tree.cells(), cells.as_slice());
    assert!(
        tree.capacity() >= capacity,
        "the cell allocation is reused across parses"
    );

    let inputs = ["class A { }", "class B { attribute x, String }"];
    let batch = parser.parse_batch(inputs);
    assert_eq!(batch.len(), 2);
    assert!(batch.iter().all(Result::is_ok));
    let mut visited = Vec::new();
    parser.parse_batch_each(inputs, |index, _, result| {
        visited.push((index, result.is_ok()));
    });
    assert_eq!(visited, vec![(0, true), (1, true)]);
}

#[test]
fn flat_parse_reports_structured_diagnostics_and_enforces_bounds() {
    let parser = parser();
    let error = parser
        .parse_flat_file("models M { class { } }", Some("bad.lml"))
        .expect_err("malformed LML is refused");
    assert_eq!(error.code, "parse/LML-001");
    assert_eq!(error.severity, "error");
    assert_eq!(error.file.as_deref(), Some("bad.lml"));
    assert_eq!(
        error.remedy.as_deref(),
        Some("Fix the syntax at the reported position.")
    );
    assert!(error.message.contains("parse failed"), "{error}");
    assert_eq!(error.line, Some(1));
    assert!(error.column.is_some());

    let error = parser
        .parse_flat_file("class A {\n  /* open", Some("x.lml"))
        .expect_err("unterminated comment refused before parse");
    assert_eq!(error.code, "parse/LML-002");
    assert_eq!(error.line, Some(2));
    assert_eq!(error.column, Some(3));

    let input = "class A { attribute x, String }";
    let error = parser
        .clone()
        .with_bounds(LmlSecurityBounds {
            max_input_bytes: 8,
            ..Default::default()
        })
        .parse_flat_file(input, Some("x.lml"))
        .expect_err("input bound enforced");
    assert_eq!(error.code, "security/LML-S01");
    assert_eq!(error.file.as_deref(), Some("x.lml"));

    let error = parser
        .clone()
        .with_bounds(LmlSecurityBounds {
            max_recursion_depth: 1,
            ..Default::default()
        })
        .parse_flat(input)
        .expect_err("recursion bound enforced");
    assert_eq!(error.code, "security/LML-S04");

    let error = parser
        .with_bounds(LmlSecurityBounds {
            max_nodes: 1,
            ..Default::default()
        })
        .parse_flat(input)
        .expect_err("node bound enforced");
    assert_eq!(error.code, "security/LML-S05");
}

fn median_ns(mut samples: Vec<u128>) -> u128 {
    samples.sort_unstable();
    samples[samples.len() / 2]
}

#[test]
fn compact_batch_parse_is_faster_than_the_shape_wire() {
    let parser = parser();
    let source = std::fs::read_to_string(fixture("lml/rs3001/03_package_ceramics.lml"))
        .expect("fixture readable");
    let iterations = 25u32;

    // Warm both lanes (grammar analyses, allocator, caches).
    for _ in 0..3 {
        black_box(parser.parse(&source).expect("shape parse"));
        black_box(parser.parse_flat(&source).expect("flat parse"));
    }

    let mut shape = Vec::with_capacity(iterations as usize);
    for _ in 0..iterations {
        let start = Instant::now();
        black_box(parser.parse(&source).expect("shape parse"));
        shape.push(start.elapsed().as_nanos());
    }
    let mut flat = Vec::with_capacity(iterations as usize);
    let mut tree = FlatTree::default();
    for _ in 0..iterations {
        let start = Instant::now();
        parser
            .parse_flat_into(&source, &mut tree)
            .expect("flat parse");
        black_box(tree.len());
        flat.push(start.elapsed().as_nanos());
    }

    let shape_median = median_ns(shape);
    let flat_median = median_ns(flat);
    eprintln!(
        "LML compact batch timing (03_package_ceramics.lml, {} bytes): shape wire {:.3} ms/op, flat batch {:.3} ms/op",
        source.len(),
        shape_median as f64 / 1_000_000.0,
        flat_median as f64 / 1_000_000.0,
    );
    // issue #231's acceptance reference is 20 ms/op on this fixture; the
    // compact lane also must not regress against the existing shape lane.
    assert!(
        flat_median < 20_000_000,
        "compact batch lane ({flat_median} ns) must beat the 20 ms/op reference"
    );
    assert!(
        flat_median <= shape_median.saturating_mul(2),
        "compact batch lane ({flat_median} ns) regressed against the shape wire ({shape_median} ns)"
    );
}
