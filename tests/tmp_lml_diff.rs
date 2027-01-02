//! Temporary differential runner: parses every fixture under `$LML_CORPUS_DIR`
//! and writes `{relative_path: {ok, canonical, error}}` JSON to `$LML_DIFF_OUT`.

use lutaml_rs::lml::{format_canonical, parse_lml};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

fn collect(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(&path, root, out);
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("lml") | Some("lutaml")
        ) {
            out.push(path);
        }
    }
}

#[test]
fn run_differential() {
    let corpus = std::env::var("LML_CORPUS_DIR").expect("LML_CORPUS_DIR");
    let out_path = std::env::var("LML_DIFF_OUT").expect("LML_DIFF_OUT");
    let root = PathBuf::from(&corpus);
    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    files.sort();
    let mut results = Map::new();
    for path in files {
        let rel = path.strip_prefix(&root).unwrap().to_string_lossy().into_owned();
        let source = std::fs::read_to_string(&path).unwrap();
        let value = match parse_lml(&source) {
            Ok(document) => json!({
                "ok": true,
                "canonical": format_canonical(&document),
            }),
            Err(error) => json!({
                "ok": false,
                "error": error.to_string(),
            }),
        };
        results.insert(rel, value);
    }
    std::fs::write(&out_path, serde_json::to_string_pretty(&Value::Object(results)).unwrap())
        .unwrap();
}
