#[test]
fn documented_moxml_revision_matches_native_and_wasm_pins() {
    let manifest = include_str!("../Cargo.toml");
    let dependency = manifest
        .lines()
        .find(|line| line.starts_with("moxml = "))
        .expect("moxml dependency");
    let revision = dependency
        .split_once("rev = \"")
        .and_then(|(_, value)| value.split('"').next())
        .expect("moxml Git revision");
    let url = "https://github.com/lutaml/moxml-rs";
    assert!(
        include_str!("../README.md").contains(&format!("{url}/commit/{revision}")),
        "README must link to the pinned moxml revision {revision}"
    );
    let source = format!("source = \"git+{url}?rev={revision}#{revision}\"");
    for (path, lockfile) in [
        ("Cargo.lock", include_str!("../Cargo.lock")),
        (
            "examples/mml-wasm/Cargo.lock",
            include_str!("../examples/mml-wasm/Cargo.lock"),
        ),
    ] {
        assert!(
            lockfile.lines().any(|line| line == source),
            "{path} must resolve the pinned moxml revision {revision}"
        );
    }
}
