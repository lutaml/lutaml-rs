#![cfg(feature = "generator")]
//! Harness self-check and machine-readable ledger shape for perf-ledger.

use serde_json::Value;
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_perf-ledger"))
        .args(args)
        .output()
        .expect("perf-ledger must launch")
}

#[test]
fn harness_self_check_and_json_ledger_shape() {
    let checklist = run(&["--self-check"]);
    assert!(
        checklist.status.success(),
        "self-check failed: {}",
        String::from_utf8_lossy(&checklist.stderr)
    );
    let stdout = String::from_utf8_lossy(&checklist.stdout);
    assert!(
        stdout.contains("self-check ok"),
        "unexpected self-check output: {stdout}"
    );

    let output = run(&["--iterations", "1", "--warmup", "0", "--format", "json"]);
    assert!(
        output.status.success(),
        "ledger run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let ledger: Value = serde_json::from_slice(&output.stdout).expect("ledger must be JSON");
    assert_eq!(ledger["schema"], "lutaml-rs-perf-ledger-v1");
    assert_eq!(ledger["harness_version"], "1");
    assert_eq!(ledger["options"]["iterations"], 1);
    assert_eq!(ledger["options"]["warmup"], 0);
    let environment = &ledger["environment"];
    for field in [
        "os",
        "arch",
        "family",
        "cpu_model",
        "rustc",
        "cargo_profile",
        "git_revision",
    ] {
        assert!(
            environment[field]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "environment.{field} must be a non-empty string"
        );
    }
    assert!(
        environment["cpu_count"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "environment.cpu_count must be positive"
    );
    let features = environment["features"]
        .as_array()
        .expect("environment.features array");
    assert!(features.iter().any(|feature| feature == "generator"));

    let fixtures = ledger["fixtures"].as_object().expect("fixtures object");
    for key in [
        "expressir_kv",
        "expressir_plan",
        "portable_bundle",
        "lml_models",
    ] {
        let path = fixtures[key]["path"].as_str().expect("fixture path");
        assert!(path.starts_with("bench/fixtures/"), "{key}: {path}");
        assert!(!path.starts_with('/'), "absolute fixture path: {path}");
        assert!(
            fixtures[key]["sha256"]
                .as_str()
                .is_some_and(|digest| digest.starts_with("sha256:")),
            "{key}: missing digest"
        );
        assert!(
            fixtures[key]["bytes"]
                .as_u64()
                .is_some_and(|bytes| bytes > 0),
            "{key}: empty fixture"
        );
    }

    let workloads = ledger["workloads"].as_object().expect("workloads object");
    let expected = [
        "executor.plan_load",
        "executor.expressir.hydrate",
        "executor.expressir.emit",
        "executor.expressir.roundtrip",
        "portable.declaration_load",
        "portable.runtime_new",
        "portable.hydrate",
        "portable.emit",
        "portable.roundtrip",
        "lml.parse",
        "lml.runtime_load",
        "lml.hydrate_all",
        "lml.transfer_json",
        "lml.transfer_xml",
        "lml.transfer_xml_parse",
    ];
    for name in expected {
        assert!(workloads.contains_key(name), "missing workload {name}");
    }
    if cfg!(feature = "xml") {
        assert!(workloads.contains_key("xml.moxml.parse_walk"));
        assert!(workloads.contains_key("xml.moxml.build_to_xml"));
        assert!(fixtures.contains_key("expressir_kv_xml"));
    } else {
        assert!(!workloads.contains_key("xml.moxml.parse_walk"));
    }
    for (name, record) in workloads {
        assert_eq!(record["unit"], "operation", "{name}");
        assert!(record["group"].is_string(), "{name}");
        assert!(record["lane"].is_string(), "{name}");
        assert!(
            record["wall_ns_min"].as_u64().is_some_and(|wall| wall > 0),
            "{name}: zero wall time"
        );
        assert_eq!(record["iterations"], 1, "{name}");
        assert!(
            record["alloc_count"]
                .as_u64()
                .is_some_and(|count| count > 0),
            "{name}: no allocations recorded"
        );
        assert!(
            record["alloc_bytes"]
                .as_u64()
                .is_some_and(|bytes| bytes > 0),
            "{name}: no allocation bytes recorded"
        );
        assert!(
            record["peak_live_bytes"]
                .as_u64()
                .is_some_and(|bytes| bytes > 0),
            "{name}: no peak bytes recorded"
        );
        assert!(
            record["output_sha256"]
                .as_str()
                .is_some_and(|digest| digest.starts_with("sha256:")),
            "{name}: missing digest"
        );
    }
}

#[test]
fn list_mode_names_workloads_without_running_them() {
    let output = run(&["--list"]);
    assert!(
        output.status.success(),
        "list failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("executor.expressir.hydrate"));
    assert!(stdout.contains("portable.roundtrip"));
    assert!(stdout.contains("lml.transfer_xml"));
}
