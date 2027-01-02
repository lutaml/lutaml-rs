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

#[test]
fn inventory_rows_map_to_existing_tracking_issues() {
    let inventory: serde_yaml::Value =
        serde_yaml::from_str(include_str!("../docs/parity/inventory.yaml")).unwrap();
    let baseline = &inventory["baseline"];
    assert_eq!(
        baseline["ruby_release"].as_str(),
        Some("v0.12.87"),
        "Ruby baseline must name the current release"
    );
    assert_eq!(
        baseline["rust_crate_version"].as_str(),
        Some(env!("CARGO_PKG_VERSION")),
        "Rust baseline must name the current crate version"
    );
    for key in ["ruby_commit", "rust_main_commit"] {
        assert_eq!(
            baseline[key].as_str().unwrap().len(),
            40,
            "baseline {key} must be a full commit SHA"
        );
    }
    let policy = &inventory["promotion_policy"];
    assert_eq!(policy["version"].as_u64(), Some(1));
    assert!(!policy["criteria"].as_sequence().unwrap().is_empty());
    let rows = inventory["features"].as_sequence().unwrap();
    for row in rows {
        let id = row["id"].as_str().unwrap();
        let status = row["status"].as_str().unwrap();
        let tracking = row["tracking_issue"].as_str().unwrap();
        assert!(!tracking.is_empty(), "{id}: empty tracking_issue");
        if id == "transforms.ruby-proc" {
            assert_eq!(tracking, "None (permanent Ruby host exclusion)");
            continue;
        }
        let prefix = "https://github.com/lutaml/lutaml-rs/issues/";
        let number: u32 = tracking
            .strip_prefix(prefix)
            .unwrap_or_else(|| panic!("{id}: unexpected tracking issue {tracking}"))
            .parse()
            .unwrap_or_else(|_| panic!("{id}: unexpected tracking issue {tracking}"));
        assert!(
            number == 98 || number == 106 || (217..=232).contains(&number),
            "{id}: tracking issue #{number} is not one of the parity issues"
        );
        // Open parity workstreams at the 2027-01-02 refresh: #221 validation,
        // #222 XML, #223 key-value/streaming/adapters, #225 mapping/defaults/
        // hooks, #228 host bridge and library boundaries, #229 umbrella,
        // #231/#232 LML, and #247/#249 native engine acceleration.
        const OPEN_PARITY_ISSUES: [u32; 10] = [221, 222, 223, 225, 228, 229, 231, 232, 247, 249];
        match status {
            "passing" => assert_eq!(
                number, 98,
                "{id}: passing rows retain the umbrella issue for regression tracking"
            ),
            "partial" | "missing" => assert!(
                OPEN_PARITY_ISSUES.contains(&number),
                "{id}: unfinished capability must map to an open parity workstream issue, found #{number}"
            ),
            "ruby-host-only" => assert!(
                OPEN_PARITY_ISSUES.contains(&number),
                "{id}: host-only boundary must map to an open parity workstream issue, found #{number}"
            ),
            other => panic!("{id}: invalid status {other}"),
        }
    }
}

#[test]
fn passing_rows_record_verifiable_promotion_evidence() {
    use std::collections::BTreeSet;
    use std::path::Path;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let inventory: serde_yaml::Value =
        serde_yaml::from_str(include_str!("../docs/parity/inventory.yaml")).unwrap();
    let ruby = inventory["baseline"]["ruby_commit"].as_str().unwrap();
    let rust = inventory["baseline"]["rust_main_commit"].as_str().unwrap();
    let rows = inventory["features"].as_sequence().unwrap();
    let mut corpus = BTreeSet::new();
    for package in ["core", "preservation", "parity"] {
        let path = root.join(format!("tests/fixtures/lutaml_corpus/{package}/index.json"));
        let index: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for case in index["cases"].as_array().unwrap() {
            corpus.insert(format!("{package}/{}", case["id"].as_str().unwrap()));
        }
    }
    let choices: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("tests/fixtures/model_choices.json")).unwrap(),
    )
    .unwrap();
    for case in choices["cases"].as_array().unwrap() {
        corpus.insert(format!("model-choices/{}", case["id"].as_str().unwrap()));
    }
    for (package, path) in [
        (
            "builtin-scalars",
            "tests/fixtures/builtin_scalars_corpus.json",
        ),
        (
            "builtin-parity",
            "tests/fixtures/builtin_parity_corpus.json",
        ),
        (
            "temporal-scalars",
            "tests/fixtures/temporal_scalars_corpus.json",
        ),
        ("scalar-parity", "tests/fixtures/scalar_parity_corpus.json"),
    ] {
        let fixture: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join(path)).unwrap()).unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            corpus.insert(format!("{package}/{}", case["id"].as_str().unwrap()));
        }
    }
    let validation: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("tests/fixtures/validation_parity/cases.json")).unwrap(),
    )
    .unwrap();
    for case in validation["cases"].as_array().unwrap() {
        corpus.insert(format!(
            "validation-parity/{}",
            case["id"].as_str().unwrap()
        ));
    }
    let when_attribute: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/when_attribute_parity/cases.json")).unwrap();
    for case in when_attribute["cases"].as_array().unwrap() {
        corpus.insert(format!("when-attribute/{}", case["id"].as_str().unwrap()));
    }
    let xml_fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/xml_parity/cases.json")).unwrap();
    for case in xml_fixture["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        corpus.insert(format!("xml-parity/{id}"));
        for index in 0..case
            .get("write")
            .and_then(|writes| writes.as_array())
            .map_or(0, Vec::len)
        {
            corpus.insert(format!("xml-parity/{id}#write-{index}"));
        }
    }
    for write_entry in xml_fixture["writes"].as_array().unwrap() {
        corpus.insert(format!(
            "xml-parity/{}",
            write_entry["id"].as_str().unwrap()
        ));
    }
    for id in [
        "collection-sorting/descending-id",
        "polymorphic-kennel/tagged",
        "polymorphic-kennel/base",
        "register-resolution/register-one-json",
        "register-resolution/register-two-json",
        "register-resolution/namespace-one-xml",
        "register-resolution/namespace-two-xml",
        "type-substitution/substitution-json",
    ] {
        corpus.insert(id.to_owned());
    }
    let mut passing = 0;
    for row in rows {
        let id = row["id"].as_str().unwrap();
        if row["status"].as_str().unwrap() != "passing" {
            assert!(
                row["promotion_evidence"].is_null(),
                "{id}: only passing rows carry promotion_evidence"
            );
            continue;
        }
        passing += 1;
        let evidence = &row["promotion_evidence"];
        assert!(!evidence.is_null(), "{id}: missing promotion_evidence");
        assert!(
            !evidence["verified"].as_str().unwrap().is_empty(),
            "{id}: missing verified date"
        );
        assert_eq!(evidence["baselines"]["ruby"].as_str(), Some(ruby), "{id}");
        assert_eq!(evidence["baselines"]["rust"].as_str(), Some(rust), "{id}");
        let cases = evidence["corpus_cases"].as_sequence().unwrap();
        assert!(!cases.is_empty(), "{id}: no corpus cases recorded");
        for case in cases {
            let case = case.as_str().unwrap();
            assert!(corpus.contains(case), "{id}: unknown corpus case {case}");
        }
        for key in ["fixtures", "tests", "commands", "test_cases"] {
            assert!(
                !evidence[key].as_sequence().unwrap().is_empty(),
                "{id}: empty {key}"
            );
        }
        for key in ["fixtures", "tests"] {
            for path in evidence[key].as_sequence().unwrap() {
                let path = path.as_str().unwrap();
                assert!(root.join(path).is_file(), "{id}: missing {key} path {path}");
            }
        }
        for test_case in evidence["test_cases"].as_sequence().unwrap() {
            let test_case = test_case.as_str().unwrap();
            let file = test_case.split("::").next().unwrap();
            assert!(
                root.join(file).is_file(),
                "{id}: test case file missing {file}"
            );
        }
    }
    assert!(passing > 0, "no rows carry promotion evidence");
}
