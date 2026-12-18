//! Executable LML codecs: class plans, inherited attributes, XML/key-value
//! wire mappings, validation, and round-trips for realistic model shapes.

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::lml::{LmlErrorKind, LmlRuntime, ModelFormat, ModelInstance, ModelValue};
use std::collections::BTreeMap;

const SHOP: &str = r#"lml "1.0"

models Shop version "2.0.0" {
  namespace ShopNs {
    uri "https://example.org/shop"
    prefix "shop"
  }

  class Item < Base {
    attribute price, Float { cardinality 0..n }
    attribute kind, String { values { "a", "b" } }
    attribute sku, String { pattern /a[0-9]+/ }
    attribute note, String { default: "none" }
    attribute stock, Integer
  }

  class Base {
    attribute id, String
  }
}
"#;

const ALI: &str = r#"namespace Namespace {
  uri "http://www.niso.org/schemas/ali/1.0/"
  prefix "ali"
}

class FreeToRead {
  attribute start_date, Date
  attribute end_date, Date
}

class LicenseRef {
  attribute start_date, Date
  attribute applies_to, String
  attribute uri, String
}

class Container {
  attribute free_to_read, FreeToRead { cardinality 0..n }
  attribute license_ref, LicenseRef { cardinality 0..n }
}

mapping xml FreeToRead {
  element "free_to_read"
  namespace Namespace
  map_attribute "start_date" start_date
  map_attribute "end_date" end_date
}

mapping xml LicenseRef {
  element "license_ref"
  namespace Namespace
  map_attribute "start_date" start_date
  map_attribute "applies_to" applies_to
  map_content uri
}

mapping xml Container {
  element "ali-container"
  namespace Namespace
  map_element "free_to_read" free_to_read
  map_element "license_ref" license_ref
}

mapping key_value FreeToRead {
  map "start_date" start_date
  map "end_date" end_date
}

mapping key_value LicenseRef {
  map "start_date" start_date
  map "applies_to" applies_to
  map "uri" uri
}

mapping key_value Container {
  map "free_to_read" free_to_read
  map "license_ref" license_ref
}
"#;

const REVIX: &str = r#"class RevisionHistory {
  attribute revisions, Revision { cardinality 0..n }
}

class Revision {
  attribute date, DateInfo { cardinality 0..n }
  attribute edition, String
  attribute contributor, Contributor { cardinality 0..n }
  attribute amend, Amendment { cardinality 0..n }
  attribute relation_type, Amendment { cardinality 0..n }
}

class DateInfo {
  attribute type, String
  attribute value, String
}

class Contributor {
  attribute person, Person
  attribute organization, Organization
}

class Amendment {
  attribute description, String
  attribute location, Location { cardinality 0..n }
  attribute classification, Classification { cardinality 0..n }
  attribute change, String { default: "modify" }
}

class Classification {
  attribute tag, String
  attribute value, String
}

class Location {
  attribute value, String { render_nil true }
  attribute type, String
}

class Name {
  attribute abbreviation, String
  attribute completename, String
}

class Organization {
  attribute name, String
  attribute subdivision, String
  attribute abbreviation, String
}

class Person {
  attribute name, Name
}

mapping xml RevisionHistory {
  element "revision-history"
  map_element "revision" revisions
}

mapping xml Revision {
  element "revision"
  map_element "date" date
  map_element "edition" edition
  map_element "contributor" contributor
  map_element "amend" amend
  map_element "relation" relation_type
}

mapping xml DateInfo {
  element "date"
  map_element "type" type
  map_element "value" value
}

mapping xml Contributor {
  element "contributor"
  map_element "person" person
  map_element "organization" organization
}

mapping xml Amendment {
  element "amend"
  map_element "description" description
  map_element "location" location
  map_element "classification" classification
  map_element "change" change
}

mapping xml Classification {
  element "classification"
  map_element "tag" tag
  map_element "value" value
}

mapping xml Location {
  element "location"
  map_content value
  map_attribute "type" type
}

mapping xml Name {
  element "name"
  map_element "abbreviation" abbreviation
  map_element "completename" completename
}

mapping xml Organization {
  element "organization"
  map_element "name" name
  map_element "subdivision" subdivision
  map_element "abbreviation" abbreviation
}

mapping xml Person {
  element "person"
  map_element "name" name
}

mapping key_value Revision {
  map "date" date
  map "edition" edition
  map "contributor" contributor
  map "amend" amend
  map "relation" relation_type
}
"#;

fn load_runtime(source: &str) -> LmlRuntime {
    LmlRuntime::from_lml(source).unwrap()
}

#[test]
fn compiled_models_flatten_inheritance_and_expose_metadata() {
    let runtime = load_runtime(SHOP);
    let item = runtime.class("Item").unwrap();
    assert_eq!(
        item.attributes
            .iter()
            .map(|attribute| attribute.name.as_str())
            .collect::<Vec<_>>(),
        vec!["id", "price", "kind", "sku", "note", "stock"]
    );
    assert!(runtime.model_class_names().contains(&"Item".to_owned()));
    let codec = runtime.codec("Item").unwrap();
    assert_eq!(codec.class_name(), "Item");
    assert!(codec.attribute("price").unwrap().collection);
    assert_eq!(codec.attribute("kind").unwrap().values, vec!["a", "b"]);
    assert!(codec.attribute("sku").unwrap().pattern.is_some());
}

#[test]
fn shop_roundtrips_inherited_attributes_defaults_and_validation() {
    let runtime = load_runtime(SHOP);
    let codec = runtime.codec("Item").unwrap();
    let input = r#"{"id":"i1","price":[1.5,2],"kind":"a","sku":"a123","stock":7}"#;
    let item = codec.from_json(input).unwrap();
    assert_eq!(item.class_name(), "Item");
    assert_eq!(item.get("id").and_then(ModelValue::as_str), Some("i1"));
    assert_eq!(item.get("stock").and_then(ModelValue::as_i64), Some(7));
    assert_eq!(item.get("note").and_then(ModelValue::as_str), Some("none"));
    let price = item.get("price").and_then(ModelValue::as_list).unwrap();
    assert_eq!(price[0].as_f64(), Some(1.5));
    assert_eq!(price[1].as_f64(), Some(2.0));

    let json = codec.to_json(&item).unwrap();
    let reparsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(reparsed["id"], "i1");
    assert_eq!(reparsed["stock"], 7);
    assert_eq!(reparsed["note"], "none");
    assert_eq!(reparsed["price"], serde_json::json!([1.5, 2.0]));
    let roundtrip = codec.from_json(&json).unwrap();
    assert_eq!(roundtrip.get("id"), item.get("id"));
    assert_eq!(roundtrip.get("note"), item.get("note"));

    // YAML and TOML share the same wire mapping and values.
    let yaml = codec.to_yaml(&item).unwrap();
    let from_yaml = codec.from_yaml(&yaml).unwrap();
    assert_eq!(from_yaml.get("id"), item.get("id"));
    assert_eq!(
        from_yaml
            .get("price")
            .and_then(ModelValue::as_list)
            .unwrap()[1]
            .as_f64(),
        Some(2.0)
    );
    let toml = codec.to_toml(&item).unwrap();
    assert!(toml.contains("stock = 7"), "{toml}");
    let from_toml = codec.from_toml(&toml).unwrap();
    assert_eq!(from_toml.get("id"), item.get("id"));
    assert_eq!(from_toml.get("stock"), item.get("stock"));

    // Default XML mapping: attributes become elements.
    let xml = codec.to_xml(&item).unwrap();
    assert!(xml.starts_with("<Item>"), "{xml}");
    assert!(xml.contains("<id>i1</id>"), "{xml}");
    assert!(xml.contains("<price>1.5</price>"), "{xml}");
    assert!(xml.contains("<note>none</note>"), "{xml}");
    let from_xml = codec.from_xml(&xml).unwrap();
    assert_eq!(from_xml.get("id"), item.get("id"));
    assert_eq!(from_xml.get("stock"), item.get("stock"));

    // Enum values and pattern validation.
    let bad_value = codec
        .from_json(r#"{"id":"i1","kind":"c","sku":"a1"}"#)
        .unwrap_err();
    assert_eq!(bad_value.kind, LmlErrorKind::Validation);
    let bad_pattern = codec
        .from_json(r#"{"id":"i1","kind":"a","sku":"zzz"}"#)
        .unwrap_err();
    assert_eq!(bad_pattern.kind, LmlErrorKind::Validation);
}

#[test]
fn rs3001_fixtures_compile_with_defaults_patterns_and_enums() {
    // Fixture 08: literal defaults of two builtin types.
    let source =
        std::fs::read_to_string("tests/fixtures/lml/rs3001/08_attribute_default_colon.lml")
            .unwrap();
    let runtime = load_runtime(&source);
    let codec = runtime.codec("Glaze").unwrap();
    let glaze = codec.from_json("{}").unwrap();
    assert_eq!(
        glaze.get("color").and_then(ModelValue::as_str),
        Some("Clear")
    );
    assert_eq!(
        glaze.get("temperature").and_then(ModelValue::as_i64),
        Some(1050)
    );
    let json = codec.to_json(&glaze).unwrap();
    assert_eq!(json, r#"{"color":"Clear","temperature":1050}"#);
    let from_xml = codec
        .from_xml("<Glaze><color>Clear</color><temperature>1050</temperature></Glaze>")
        .unwrap();
    assert_eq!(
        from_xml.get("temperature").and_then(ModelValue::as_i64),
        Some(1050)
    );

    // Fixture 06: `values { }` on an unresolved type acts as a string enum.
    let source =
        std::fs::read_to_string("tests/fixtures/lml/rs3001/06_attribute_values_set.lml").unwrap();
    let runtime = load_runtime(&source);
    let codec = runtime.codec("Studio").unwrap();
    assert!(codec.from_json(r#"{"firing_profile":"low"}"#).is_ok());
    assert_eq!(
        codec
            .from_json(r#"{"firing_profile":"other"}"#)
            .unwrap_err()
            .kind,
        LmlErrorKind::Validation
    );

    // Fixture 07: a Ruby-style anchored pattern.
    let source =
        std::fs::read_to_string("tests/fixtures/lml/rs3001/07_attribute_pattern.lml").unwrap();
    let runtime = load_runtime(&source);
    let codec = runtime.codec("Studio").unwrap();
    assert!(codec.from_json(r##"{"color":"#a1b2c3"}"##).is_ok());
    let invalid = codec.from_json(r##"{"color":"#xyz"}"##).unwrap_err();
    assert_eq!(invalid.kind, LmlErrorKind::Validation);

    // Fixture 05: cardinality 0..n is a collection.
    let source =
        std::fs::read_to_string("tests/fixtures/lml/rs3001/05_attribute_cardinality_unbounded.lml")
            .unwrap();
    let runtime = load_runtime(&source);
    let codec = runtime.codec("Studio").unwrap();
    assert!(codec.attribute("batch_ids").unwrap().collection);
    let studio = codec.from_json(r#"{"batch_ids":["b1","b2"]}"#).unwrap();
    assert_eq!(
        studio
            .get("batch_ids")
            .and_then(ModelValue::as_list)
            .unwrap()
            .len(),
        2
    );
    let yaml = codec.to_yaml(&studio).unwrap();
    assert_eq!(
        codec
            .from_yaml(&yaml)
            .unwrap()
            .get("batch_ids")
            .and_then(ModelValue::as_list)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn required_attributes_and_bad_casts_return_typed_errors() {
    let runtime = load_runtime("class Required {\n  attribute name, String { cardinality 1 }\n}");
    let codec = runtime.codec("Required").unwrap();
    let missing = codec.from_json("{}").unwrap_err();
    assert_eq!(missing.kind, LmlErrorKind::Validation);
    assert!(missing.message.contains("required"));

    let runtime = load_runtime("class Dated { attribute when, Date }");
    let codec = runtime.codec("Dated").unwrap();
    let bad_cast = codec.from_json(r#"{"when":"not-a-date"}"#).unwrap_err();
    assert_eq!(bad_cast.kind, LmlErrorKind::Cast);

    assert_eq!(
        runtime.codec("Missing").unwrap_err().kind,
        LmlErrorKind::Invalid
    );
}

#[test]
fn ali_shaped_model_roundtrips_xml_namespaces_attributes_and_content() {
    let runtime = load_runtime(ALI);
    let free_codec = runtime.codec("FreeToRead").unwrap();
    let free_xml = r#"<free_to_read xmlns="http://www.niso.org/schemas/ali/1.0/" start_date="2014-01-01" end_date="2014-12-31"/>"#;
    let free = free_codec.from_xml(free_xml).unwrap();
    assert_eq!(
        free.get("start_date").and_then(ModelValue::as_str),
        Some("2014-01-01")
    );
    assert_eq!(free_codec.to_xml(&free).unwrap(), free_xml);

    let license_codec = runtime.codec("LicenseRef").unwrap();
    let license_xml = r#"<license_ref xmlns="http://www.niso.org/schemas/ali/1.0/" start_date="2015-02-03" applies_to="http://www.examplesite.org/licenses">http://example.org/license</license_ref>"#;
    let license = license_codec.from_xml(license_xml).unwrap();
    assert_eq!(
        license.get("uri").and_then(ModelValue::as_str),
        Some("http://example.org/license")
    );
    assert_eq!(license_codec.to_xml(&license).unwrap(), license_xml);

    let container_codec = runtime.codec("Container").unwrap();
    let container_xml = r#"<ali-container xmlns="http://www.niso.org/schemas/ali/1.0/"><free_to_read start_date="2014-01-01" end_date="2014-12-31"/><free_to_read start_date="2015-02-03"/><license_ref start_date="2015-02-03" applies_to="http://www.examplesite.org/licenses">http://example.org/license</license_ref></ali-container>"#;
    let container = container_codec.from_xml(container_xml).unwrap();
    assert_eq!(
        container
            .get("free_to_read")
            .and_then(ModelValue::as_list)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(container_codec.to_xml(&container).unwrap(), container_xml);
    let reparsed = container_codec
        .from_xml(&container_codec.to_xml(&container).unwrap())
        .unwrap();
    assert_eq!(reparsed, container);

    // Key-value family mapping on the same model.
    let container_json = r#"{"free_to_read":[{"start_date":"2014-01-01"},{"start_date":"2015-02-03"}],"license_ref":[{"start_date":"2015-02-03","applies_to":"x","uri":"http://example.org/license"}]}"#;
    let from_json = container_codec.from_json(container_json).unwrap();
    assert_eq!(
        from_json
            .get("free_to_read")
            .and_then(ModelValue::as_list)
            .unwrap()[0]
            .as_instance()
            .unwrap()
            .get("start_date")
            .and_then(ModelValue::as_str),
        Some("2014-01-01")
    );
    let json = container_codec.to_json(&from_json).unwrap();
    let json_value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json_value["free_to_read"][1]["start_date"], "2015-02-03");
    assert_eq!(
        json_value["license_ref"][0]["uri"],
        "http://example.org/license"
    );
    let from_yaml = container_codec
        .from_yaml(&container_codec.to_yaml(&from_json).unwrap())
        .unwrap();
    assert_eq!(from_yaml, from_json);

    // Explicit mapping rule on a key_value declaration renames the wire.
    let yaml_runtime = load_runtime(
        "models M {\n  class Widget {\n    attribute name, String\n    mapping yaml { map \"full-name\", to: \"name\" }\n  }\n}",
    );
    let widget = yaml_runtime.codec("Widget").unwrap();
    let instance = widget
        .from_map(&BTreeMap::from([(
            "name".to_owned(),
            ModelValue::string("w"),
        )]))
        .unwrap();
    assert!(widget.to_yaml(&instance).unwrap().contains("full-name"));
}

#[test]
fn revix_shaped_model_roundtrips_renames_content_render_nil_and_defaults() {
    let runtime = load_runtime(REVIX);
    let location_codec = runtime.codec("Location").unwrap();
    let location = location_codec
        .from_map(&BTreeMap::from([(
            "type".to_owned(),
            ModelValue::string("whole"),
        )]))
        .unwrap();
    assert_eq!(
        location_codec.to_xml(&location).unwrap(),
        r#"<location type="whole"/>"#
    );
    let content = location_codec
        .from_xml(r#"<location type="clause">4.0</location>"#)
        .unwrap();
    assert_eq!(
        content.get("value").and_then(ModelValue::as_str),
        Some("4.0")
    );
    assert_eq!(
        location_codec.to_xml(&content).unwrap(),
        r#"<location type="clause">4.0</location>"#
    );

    let amendment_codec = runtime.codec("Amendment").unwrap();
    let amendment = amendment_codec
        .from_xml("<amend><description>Approved edition</description></amend>")
        .unwrap();
    assert_eq!(
        amendment.get("change").and_then(ModelValue::as_str),
        Some("modify")
    );
    assert!(amendment_codec
        .to_xml(&amendment)
        .unwrap()
        .contains("<change>modify</change>"));

    let revision_codec = runtime.codec("Revision").unwrap();
    let revision_xml = r#"<revision><date><type>published</type><value>2012-04</value></date><edition>1.0.0</edition><contributor><person><name><abbreviation>JMS</abbreviation><completename>J. Michael Straczynski</completename></name></person></contributor><amend><description>Approved edition of S-102</description></amend><relation><description>Related</description></relation></revision>"#;
    let revision = revision_codec.from_xml(revision_xml).unwrap();
    let relation = revision
        .get("relation_type")
        .and_then(ModelValue::as_list)
        .unwrap();
    assert_eq!(relation.len(), 1);
    assert_eq!(
        relation[0]
            .as_instance()
            .unwrap()
            .get("description")
            .and_then(ModelValue::as_str),
        Some("Related")
    );
    let emitted = revision_codec.to_xml(&revision).unwrap();
    assert!(emitted.contains("<relation>"), "{emitted}");
    assert!(!emitted.contains("relation_type"), "{emitted}");
    assert_eq!(revision_codec.from_xml(&emitted).unwrap(), revision);

    // The key_value family keeps the same relation wire name.
    let revision_json = revision_codec.to_json(&revision).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&revision_json).unwrap();
    assert!(parsed.get("relation").is_some(), "{revision_json}");
    assert!(parsed.get("relation_type").is_none(), "{revision_json}");
    let from_json = revision_codec.from_json(&revision_json).unwrap();
    assert_eq!(from_json, revision);
    let yaml = revision_codec.to_yaml(&revision).unwrap();
    assert!(yaml.contains("relation"), "{yaml}");
    assert_eq!(revision_codec.from_yaml(&yaml).unwrap(), revision);

    let history_codec = runtime.codec("RevisionHistory").unwrap();
    let history = history_codec
        .from_xml(
            r#"<revision-history><revision><edition>1.0.0</edition></revision><revision><edition>2.0.0</edition></revision></revision-history>"#,
        )
        .unwrap();
    assert_eq!(
        history
            .get("revisions")
            .and_then(ModelValue::as_list)
            .unwrap()
            .len(),
        2
    );
    let toml = history_codec.to_toml(&history).unwrap();
    assert!(toml.contains("[[revisions]]"), "{toml}");
    let from_toml = history_codec.from_toml(&toml).unwrap();
    assert_eq!(from_toml, history);
    let from_xml = history_codec
        .from_xml(&history_codec.to_xml(&history).unwrap())
        .unwrap();
    assert_eq!(from_xml, history);
}

#[test]
fn instance_value_map_and_instance_level_conversion() {
    let runtime = load_runtime(SHOP);
    let codec = runtime.codec("Item").unwrap();
    let mut map = BTreeMap::new();
    map.insert("id".to_owned(), ModelValue::string("i1"));
    map.insert("stock".to_owned(), ModelValue::integer(5));
    map.insert(
        "price".to_owned(),
        ModelValue::list(vec![ModelValue::text(BuiltinType::Float, "3.5")]),
    );
    map.insert("kind".to_owned(), ModelValue::string("a"));
    map.insert("sku".to_owned(), ModelValue::string("a1"));
    let item = codec.from_map(&map).unwrap();
    assert_eq!(item.to_map().len(), 6);
    assert_eq!(item.get("note").and_then(ModelValue::as_str), Some("none"));
    let json = item.to_json().unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["stock"], 5);
    assert_eq!(value["price"], serde_json::json!([3.5]));
    let from_format = codec.from_format(ModelFormat::Json, &json).unwrap();
    assert_eq!(from_format, item);
    assert!(item.to_xml().unwrap().starts_with("<Item>"));
    assert_eq!(
        codec.to_format(ModelFormat::Yaml, &item).unwrap(),
        item.to_yaml().unwrap()
    );
    let instance = ModelInstance::new("Item");
    assert!(instance.to_json().is_err());
}

#[test]
fn transitive_require_and_include_resolve_model_references() {
    let base = format!("lutaml-rs-lml-exec-{}", std::process::id());
    let dir = std::env::temp_dir().join(base);
    std::fs::create_dir_all(&dir).unwrap();
    let base_file = dir.join("base.lml");
    let mid_file = dir.join("mid.lml");
    let extra_file = dir.join("extra.lml");
    let root_file = dir.join("root.lml");
    std::fs::write(&base_file, "class Base {\n  attribute id, String\n}\n").unwrap();
    std::fs::write(
        &mid_file,
        "require \"base.lml\"\n\nclass Mid {\n  attribute base_ref, Base\n}\n",
    )
    .unwrap();
    std::fs::write(&extra_file, "class Extra {\n  attribute value, String\n}\n").unwrap();
    std::fs::write(
        &root_file,
        "require \"mid.lml\"\ninclude \"extra.lml\"\n\nclass Root {\n  attribute mid, Mid\n  attribute extra, Extra { cardinality 0..n }\n}\n",
    )
    .unwrap();

    let runtime = LmlRuntime::from_file(&root_file).unwrap();
    assert!(runtime.class("Base").is_some());
    assert!(runtime.class("Mid").is_some());
    assert!(runtime.class("Extra").is_some());
    assert!(runtime.class("Root").is_some());

    let codec = runtime.codec("Root").unwrap();
    let root = codec
        .from_json(r#"{"mid":{"base_ref":{"id":"b1"}},"extra":[{"value":"e"}]}"#)
        .unwrap();
    let mid = root.get("mid").and_then(ModelValue::as_instance).unwrap();
    assert_eq!(
        mid.get("base_ref")
            .and_then(ModelValue::as_instance)
            .and_then(|base| base.get("id"))
            .and_then(ModelValue::as_str),
        Some("b1")
    );
    let json = codec.to_json(&root).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["mid"]["base_ref"]["id"], "b1");
    assert_eq!(parsed["extra"][0]["value"], "e");
    let xml = codec.to_xml(&root).unwrap();
    assert!(xml.contains("<base_ref><id>b1</id></base_ref>"), "{xml}");
    assert_eq!(codec.from_xml(&xml).unwrap(), root);

    let _ = std::fs::remove_file(&base_file);
    let _ = std::fs::remove_file(&mid_file);
    let _ = std::fs::remove_file(&extra_file);
    let _ = std::fs::remove_file(&root_file);
    let _ = std::fs::remove_dir(&dir);
}

#[test]
fn mapping_key_value_rename_and_xml_attribute_role_plan() {
    let source = r#"models M {
  namespace CeramicsNs {
    uri "http://example.com/ceramics"
    prefix "cer"
  }

  class Ceramic {
    attribute location, String
    attribute kiln, String
    attribute notes, String
  }
}

mapping xml Ceramic {
  element "ceramic"
  namespace CeramicsNs
  map_element "location" location
  map_attribute "kiln" kiln
  map_content notes
}

mapping key_value Ceramic {
  map "full-name" location
  map "kiln_name" kiln
  map "notes" notes
}
"#;
    let runtime = load_runtime(source);
    let codec = runtime.codec("Ceramic").unwrap();
    let ceramic = codec
        .from_map(&BTreeMap::from([
            ("location".to_owned(), ModelValue::string("Paris")),
            ("kiln".to_owned(), ModelValue::string("Electric")),
            ("notes".to_owned(), ModelValue::string("fine")),
        ]))
        .unwrap();
    let xml = codec.to_xml(&ceramic).unwrap();
    assert_eq!(
        xml,
        r#"<ceramic xmlns="http://example.com/ceramics" kiln="Electric"><location>Paris</location>fine</ceramic>"#
    );
    assert_eq!(codec.from_xml(&xml).unwrap(), ceramic);
    let json = codec.to_json(&ceramic).unwrap();
    assert!(json.contains("\"full-name\":\"Paris\""), "{json}");
    assert!(json.contains("\"kiln_name\":\"Electric\""), "{json}");
    assert_eq!(codec.from_json(&json).unwrap(), ceramic);

    let default_attr_runtime =
        load_runtime("class Tagged {\n  attribute lang as :attribute\n  attribute body, String\n}");
    let tagged = default_attr_runtime.codec("Tagged").unwrap();
    let tag = tagged
        .from_map(&BTreeMap::from([
            ("lang".to_owned(), ModelValue::string("en")),
            ("body".to_owned(), ModelValue::string("hi")),
        ]))
        .unwrap();
    assert_eq!(
        tagged.to_xml(&tag).unwrap(),
        r#"<Tagged lang="en"><body>hi</body></Tagged>"#
    );
    assert_eq!(
        tagged
            .from_xml(r#"<Tagged lang="en"><body>hi</body></Tagged>"#)
            .unwrap(),
        tag
    );
}

#[test]
fn enum_typed_attributes_data_types_and_populated_graph_compile() {
    let source = r#"enum Finish {
  value Porcelain
  value Stoneware
}

data_type Stock {
  attribute place, String
}

class Vessel {
  attribute finish, Finish
  attribute stock, Stock
}
"#;
    let runtime = load_runtime(source);
    let codec = runtime.codec("Vessel").unwrap();
    let vessel = codec
        .from_json(r#"{"finish":"Porcelain","stock":{"place":"Paris"}}"#)
        .unwrap();
    assert_eq!(
        vessel
            .get("stock")
            .and_then(ModelValue::as_instance)
            .and_then(|stock| stock.get("place"))
            .and_then(ModelValue::as_str),
        Some("Paris")
    );
    assert_eq!(
        codec.from_json(r#"{"finish":"Plastic"}"#).unwrap_err().kind,
        LmlErrorKind::Validation
    );
    let xml = codec.to_xml(&vessel).unwrap();
    assert_eq!(
        xml,
        "<Vessel><finish>Porcelain</finish><stock><place>Paris</place></stock></Vessel>"
    );
    assert_eq!(codec.from_xml(&xml).unwrap(), vessel);
    assert_eq!(
        codec.to_hash(&vessel).unwrap().get("finish"),
        vessel.get("finish")
    );

    // The fully populated document graph compiles even though it carries
    // optional metadata the simple XML plan does not execute (mixed content
    // and map_value).
    let populated = std::fs::read_to_string("tests/fixtures/lml/populated/expected.lml").unwrap();
    let runtime = LmlRuntime::from_lml(&populated).unwrap();
    let item = runtime.codec("Item").unwrap();
    assert!(item.attribute("code").unwrap().collection);
    assert!(runtime.codec("Base").is_ok());
}
