fn locked_moxml(lockfile: &str) -> String {
    let marker = "name = \"moxml\"\nversion = \"";
    let start = lockfile.find(marker).expect("moxml lockfile entry") + marker.len();
    lockfile[start..]
        .split('"')
        .next()
        .expect("moxml locked version")
        .to_owned()
}

#[test]
fn documented_moxml_revision_matches_native_and_wasm_pins() {
    let locked = locked_moxml(include_str!("../Cargo.lock"));
    assert_eq!(
        locked,
        locked_moxml(include_str!("../examples/mml-wasm/Cargo.lock")),
        "native and wasm example locks must resolve the same moxml version"
    );
    let manifest = include_str!("../Cargo.toml");
    let dependency = manifest
        .lines()
        .find(|line| line.starts_with("moxml = "))
        .expect("moxml dependency");
    assert!(
        !dependency.contains("version = \"="),
        "moxml is a compatible range, not an exact pin: {dependency}"
    );
    assert!(
        include_str!("../README.md").contains(&format!("`moxml` crate (locked at {locked})")),
        "README must document the locked moxml version {locked}"
    );
}
