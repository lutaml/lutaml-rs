#![cfg(feature = "generator")]

#[test]
fn inventory_has_resolved_yaml_and_defaults_entries() {
    // Deserialize through YAML Value so duplicate mapping keys are rejected too.
    let inventory: serde_yaml::Value =
        serde_yaml::from_str(include_str!("../docs/parity/inventory.yaml")).unwrap();
    let features = inventory["features"].as_sequence().unwrap();
    for id in ["defaults", "format.yaml"] {
        let rows: Vec<_> = features.iter().filter(|row| row["id"] == id).collect();
        assert_eq!(rows.len(), 1, "expected one inventory entry for {id}");
        let row = rows[0];
        assert!(row["scope"].as_str().unwrap().contains("XML hash mapping"));
        assert!(row["rust_evidence"]
            .as_sequence()
            .unwrap()
            .iter()
            .any(|path| path.as_str() == Some("tests/parity.rs")));
    }
}

#[test]
fn parity_target_has_no_merge_markers() {
    // Keep this in a separate target so it can diagnose an unparseable harness.
    for (index, line) in include_str!("parity.rs").lines().enumerate() {
        assert!(
            !["<<<<<<<", "=======", ">>>>>>>", "|||||||"]
                .iter()
                .any(|marker| line.starts_with(marker)),
            "unresolved merge marker at tests/parity.rs:{}",
            index + 1
        );
    }
}

#[test]
fn parity_target_compiles() {
    // Run from this independent target so syntax errors in parity.rs are test failures.
    let mut command = std::process::Command::new(env!("CARGO"));
    command
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["test", "--locked", "--test", "parity", "--no-run"]);
    if cfg!(feature = "xml") {
        command.args(["--features", "xml"]);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "parity target failed to compile:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
