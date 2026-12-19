#[test]
fn documented_moxml_revision_matches_native_and_wasm_pins() {
    let manifest = include_str!("../Cargo.toml");
    let dependency = manifest
        .lines()
        .find(|line| line.starts_with("moxml = "))
        .expect("moxml dependency");
    let version = dependency
        .split_once("version = \"")
        .and_then(|(_, value)| value.split('"').next())
        .map(|value| value.trim_start_matches('='))
        .expect("moxml version pin");
    assert!(
        include_str!("../README.md").contains(&format!("`moxml` crate `={version}`")),
        "README must document the pinned moxml version {version}"
    );
    let source = format!(
        "name = \"moxml\"\nversion = \"{version}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\""
    );
    for (path, lockfile) in [
        ("Cargo.lock", include_str!("../Cargo.lock")),
        (
            "examples/mml-wasm/Cargo.lock",
            include_str!("../examples/mml-wasm/Cargo.lock"),
        ),
    ] {
        assert!(
            lockfile.contains(&source),
            "{path} must resolve the pinned moxml version {version}"
        );
    }
}
