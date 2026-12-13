//! Keep this test dependency-free so `rustc --test tests/merge_conflicts.rs`
//! can diagnose unresolved merges even when the library cannot compile.
#[test]
fn codec_and_parity_sources_have_no_merge_conflict_markers() {
    let mut conflicts = Vec::new();
    for (path, contents) in [
        ("src/codecs/mod.rs", include_str!("../src/codecs/mod.rs")),
        ("tests/parity.rs", include_str!("parity.rs")),
        (
            "docs/parity/inventory.yaml",
            include_str!("../docs/parity/inventory.yaml"),
        ),
    ] {
        for (index, line) in contents.lines().enumerate() {
            if line.starts_with("<<<<<<<")
                || line.starts_with("|||||||")
                || line == "======="
                || line.starts_with(">>>>>>>")
            {
                conflicts.push(format!("{path}:{}: {line}", index + 1));
            }
        }
    }
    assert!(
        conflicts.is_empty(),
        "unresolved merge conflict markers:\n{}",
        conflicts.join("\n")
    );
}
