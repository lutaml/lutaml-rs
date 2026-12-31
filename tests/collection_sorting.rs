#![cfg(feature = "generator")]

#[cfg(feature = "xml")]
#[allow(dead_code)]
mod support;

use lutaml_rs::{contracts::ErrorReason, lml, InputFormat};
use serde_json::{json, Value};

const SCHEMA: &[u8] = include_bytes!("fixtures/collection_sorting.json");

#[test]
fn loader_resolves_sort_keys_and_rejects_unknown_policies() {
    let schema: Value = serde_json::from_slice(SCHEMA).unwrap();
    let path = "/models/SortedItems@default/attributes/0/collection/sort";
    for (member, value) in [
        ("by", json!("unknown")),
        ("direction", json!("sideways")),
        ("ties", json!("reverse")),
        ("missing", json!("first")),
    ] {
        let mut invalid = schema.clone();
        invalid.pointer_mut(path).unwrap()[member] = value;
        let error = lml::load(&serde_json::to_vec(&invalid).unwrap(), InputFormat::Json)
            .expect_err("invalid sort declaration");
        assert_eq!(error.reason, ErrorReason::InvalidDocument);
        assert_eq!(error.location, format!("{path}/{member}"));
    }
    let snapshot = lml::load(SCHEMA, InputFormat::Json).unwrap();
    let yaml_value: serde_yaml::Value = serde_yaml::from_slice(SCHEMA).unwrap();
    let yaml = serde_yaml::to_string(&yaml_value).unwrap();
    assert_eq!(
        lml::load(yaml.as_bytes(), InputFormat::Yaml)
            .unwrap()
            .checksum(),
        snapshot.checksum()
    );
}

#[test]
fn generated_lml_codecs_apply_declared_collection_sorting() {
    let snapshot = lml::load(SCHEMA, InputFormat::Json).unwrap();
    let artifacts = lutaml_rs::artifacts::Artifacts::generate(&snapshot).unwrap();
    let lml = &artifacts.files["lml_codecs.rs"];
    assert!(
        lml.contains("model.__lml_sort_collections();"),
        "LML readers must sort decoded collections"
    );
    assert!(
        lml.contains("sorted.__lml_sort_collections();"),
        "LML writers must sort a copy before encoding"
    );
    let json = &artifacts.files["json_codecs.rs"];
    assert!(json.contains("model.__lml_sort_collections();"));
}

#[cfg(feature = "xml")]
#[test]
fn generated_readers_and_writers_sort_without_changing_the_model() {
    support::run_consumer(
        "collection-sorting-consumer",
        SCHEMA,
        &[],
        r##"
#[cfg(test)]
mod sorting {
    use super::{json_codecs::*, models::*, xml_codecs::*};

    fn names(items: &Presence<Vec<Box<SortItem>>>) -> Vec<&str> {
        let Presence::Value(items) = items else { panic!("expected items") };
        items.iter().map(|item| match &item.name {
            Presence::Value(name) => name.as_str(),
            _ => panic!("expected name"),
        }).collect()
    }

    #[test]
    fn json_boundaries_and_manual_resort() {
        let input = r#"{"items":[{"name":"absent"},{"id":"1","name":"one"},{"id":"3","name":"first"},{"id":null,"name":"null"},{"id":"3","name":"second"}],"plain":[{"id":"1","name":"one"},{"id":"3","name":"first"}]}"#;
        let expected = ["first", "second", "one", "absent", "null"];
        let decoded = read_SortedItems_json(input).unwrap();
        assert_eq!(names(&decoded.items), expected);
        assert_eq!(names(&decoded.plain), ["one", "first"]);
        let mut authored: SortedItems = serde_json::from_str(input).unwrap();
        let before = authored.clone();
        let output: SortedItems = serde_json::from_str(&write_SortedItems_json(&authored).unwrap()).unwrap();
        assert_eq!(names(&output.items), expected);
        assert_eq!(names(&output.plain), ["one", "first"]);
        assert_eq!(authored, before);
        authored.sort_items();
        assert_eq!(names(&authored.items), expected);
        assert!(matches!(authored.items, Presence::Value(ref items) if
            matches!(items[3].id, Presence::Absent) && matches!(items[4].id, Presence::Null)));
    }

    #[test]
    fn numeric_keys_use_exact_signed_order_and_stable_ties() {
        let model = read_NumericItems_json(r#"{"items":[
            {"rank":"1000000000000000000000000","name":"huge"},
            {"rank":"-0","name":"first zero"},
            {"rank":"-2","name":"negative"},
            {"rank":"+000","name":"second zero"},
            {"rank":"10","name":"ten"},
            {"rank":"2","name":"two"},
            {"name":"missing"}
        ]}"#).unwrap();
        assert_eq!(names(&model.items), ["negative", "first zero", "second zero", "two", "ten", "huge", "missing"]);
    }

    #[test]
    fn token_keys_sort_lexically_with_missing_last() {
        let input = r#"{"items":[{"code":"u-2","name":"two"},{"name":"missing"},{"code":"u-10","name":"ten"},{"code":"u-1","name":"one"}]}"#;
        let expected = ["one", "ten", "two", "missing"];
        let model = read_TokenItems_json(input).unwrap();
        assert_eq!(names(&model.items), expected);
        let output: TokenItems = serde_json::from_str(&write_TokenItems_json(&model).unwrap()).unwrap();
        assert_eq!(names(&output.items), expected);
        assert_eq!(model, output);
        let xml = br#"<token-items><item code="u-2" name="two"/><item name="missing"/><item code="u-10" name="ten"/><item code="u-1" name="one"/></token-items>"#;
        let xml_model = read_TokenItems_xml(xml).unwrap();
        assert_eq!(names(&xml_model.items), expected);
        let wire = write_TokenItems_xml(&xml_model).unwrap();
        let positions = expected.map(|name| wire.find(&format!("name=\"{name}\"")).unwrap());
        assert!(positions.windows(2).all(|w| w[0] < w[1]), "{wire}");
    }

    #[test]
    fn xml_numeric_keys_use_exact_signed_order_and_stable_ties() {
        let input = br#"<numeric-items><item rank="10" name="ten"/><item rank="-0" name="zero"/><item rank="+000" name="zero2"/><item rank="2" name="two"/><item rank="-2" name="negative"/><item name="missing"/></numeric-items>"#;
        let expected = ["negative", "zero", "zero2", "two", "ten", "missing"];
        let model = read_NumericItems_xml(input).unwrap();
        assert_eq!(names(&model.items), expected);
        let wire = write_NumericItems_xml(&model).unwrap();
        let positions = expected.map(|name| wire.find(&format!("name=\"{name}\"")).unwrap());
        assert!(positions.windows(2).all(|w| w[0] < w[1]), "{wire}");
    }

    #[test]
    fn xml_boundaries() {
        let input = br#"<items><item name="missing"/><item id="1" name="one"/><item id="3" name="first"/><item id="3" name="second"/><plain id="1" name="one"/><plain id="3" name="first"/></items>"#;
        let expected = ["first", "second", "one", "missing"];
        let mut model = read_SortedItems_xml(input).unwrap();
        assert_eq!(names(&model.items), expected);
        assert_eq!(names(&model.plain), ["one", "first"]);
        let Presence::Value(items) = &mut model.items else { panic!() };
        items.rotate_left(2);
        let before = model.clone();
        let wire = write_SortedItems_xml(&model).unwrap();
        let positions = expected.map(|name| wire.find(&format!("name=\"{name}\"")).unwrap());
        assert!(positions.windows(2).all(|w| w[0] < w[1]), "{wire}");
        assert!(wire.find("<plain id=\"1\"").unwrap() < wire.find("<plain id=\"3\"").unwrap());
        assert_eq!(model, before);
    }
}
"##,
        "\"xml\"",
        &Default::default(),
    );
}
