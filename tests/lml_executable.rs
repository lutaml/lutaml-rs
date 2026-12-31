//! Executable LML codecs: class plans, inherited attributes, XML/key-value
//! wire mappings, validation, and round-trips for realistic model shapes.

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::xml::{XmlExecutor, XmlPlanClass, XmlPlanSet};
use lutaml_rs::executor::{FieldValue, HydratedValue};
use lutaml_rs::lml::{LmlErrorKind, LmlRuntime, ModelFormat, ModelInstance, ModelValue};
use lutaml_rs::plan::{Plan, PlanGraph, ScalarType, XmlRow, XmlRowKind};
use std::collections::{BTreeMap, BTreeSet};

fn executable_fixture(name: &str) -> String {
    std::fs::read_to_string(format!("tests/fixtures/lml/executable/{name}"))
        .unwrap_or_else(|error| panic!("cannot read fixture {name}: {error}"))
}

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

#[test]
fn keyed_key_value_rules_execute_map_key_and_map_value() {
    let runtime = load_runtime(&executable_fixture("keyed.lml"));

    let registry = runtime.codec("Registry").unwrap();
    let registry_json = r#"{"entries":{"a":"Alpha","b":"Beta"}}"#;
    let registry_instance = registry.from_json(registry_json).unwrap();
    let entries = registry_instance
        .get("entries")
        .and_then(ModelValue::as_list)
        .unwrap();
    assert_eq!(entries.len(), 2);
    let first = entries[0].as_instance().unwrap();
    assert_eq!(first.get("id").and_then(ModelValue::as_str), Some("a"));
    assert_eq!(
        first.get("name").and_then(ModelValue::as_str),
        Some("Alpha")
    );
    assert_eq!(registry.to_json(&registry_instance).unwrap(), registry_json);
    let yaml = registry.to_yaml(&registry_instance).unwrap();
    assert!(yaml.contains("a: Alpha"), "{yaml}");
    let from_yaml = registry.from_yaml(&yaml).unwrap();
    assert_eq!(from_yaml.get("entries"), registry_instance.get("entries"));
    let toml = registry.to_toml(&registry_instance).unwrap();
    assert_eq!(
        registry.from_toml(&toml).unwrap().get("entries"),
        registry_instance.get("entries")
    );

    // Key-only keyed collection: the map key materializes the child key
    // attribute and child objects omit it on emission.
    let catalog = runtime.codec("Catalog").unwrap();
    let catalog_json = r#"{"groups":{"g1":{"title":"One"},"g2":{"title":"Two"}}}"#;
    let catalog_instance = catalog.from_json(catalog_json).unwrap();
    let groups = catalog_instance
        .get("groups")
        .and_then(ModelValue::as_list)
        .unwrap();
    assert_eq!(groups.len(), 2);
    let first_group = groups[0].as_instance().unwrap();
    assert_eq!(
        first_group.get("id").and_then(ModelValue::as_str),
        Some("g1")
    );
    assert_eq!(
        first_group.get("title").and_then(ModelValue::as_str),
        Some("One")
    );
    assert_eq!(catalog.to_json(&catalog_instance).unwrap(), catalog_json);
    let catalog_yaml = catalog.to_yaml(&catalog_instance).unwrap();
    assert_eq!(
        catalog.from_yaml(&catalog_yaml).unwrap().get("groups"),
        catalog_instance.get("groups")
    );

    // `map_value to_instance` is the same value attribute as as_attribute.
    let to_instance = load_runtime(
        "class Entry {\n  attribute id, String\n  attribute name, String\n}\nclass Registry {\n  attribute entries, Entry { cardinality 0..n }\n}\nmapping key_value Entry {\n  map \"id\" id\n  map \"name\" name\n}\nmapping key_value Registry {\n  map \"entries\" entries\n  map_key as_attribute id\n  map_value to_instance name\n}\n",
    );
    let codec = to_instance.codec("Registry").unwrap();
    let instance = codec.from_json(registry_json).unwrap();
    assert_eq!(codec.to_json(&instance).unwrap(), registry_json);

    // Keyed rules need a model collection target to attach to.
    let bad = load_runtime(
        "class Only {\n  attribute name, String\n}\nmapping key_value Only {\n  map \"name\" name\n  map_key to_instance id\n}\n",
    );
    let error = bad.codec("Only").unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Validation);
    assert!(error.message.contains("map_key"), "{}", error.message);
}

#[test]
fn non_null_model_defaults_materialize_model_and_scalar_fields() {
    let runtime = load_runtime(&executable_fixture("defaults.lml"));
    let person_codec = runtime.codec("Person").unwrap();
    let person = person_codec.from_json(r#"{"name":"Ada"}"#).unwrap();

    let address = person
        .get("address")
        .and_then(ModelValue::as_instance)
        .unwrap();
    assert_eq!(
        address.get("city").and_then(ModelValue::as_str),
        Some("Paris")
    );
    assert_eq!(address.get("zip").and_then(ModelValue::as_i64), Some(75001));
    assert_eq!(
        address.get("country").and_then(ModelValue::as_str),
        Some("FR")
    );

    let previous = person
        .get("previous")
        .and_then(ModelValue::as_list)
        .unwrap();
    assert_eq!(previous.len(), 1);
    let previous_address = previous[0].as_instance().unwrap();
    assert_eq!(
        previous_address.get("city").and_then(ModelValue::as_str),
        Some("Lyon")
    );
    assert_eq!(
        previous_address.get("country").and_then(ModelValue::as_str),
        Some("FR")
    );

    let grades = person.get("grades").and_then(ModelValue::as_list).unwrap();
    assert_eq!(
        grades
            .iter()
            .filter_map(ModelValue::as_i64)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        person.get("note").and_then(ModelValue::as_str),
        Some("none")
    );
    person_codec.validate(&person).unwrap();

    let json = person_codec.to_json(&person).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["address"]["city"], "Paris");
    assert_eq!(parsed["address"]["zip"], 75001);
    assert_eq!(parsed["address"]["country"], "FR");
    assert_eq!(parsed["previous"][0]["country"], "FR");
    assert_eq!(parsed["grades"], serde_json::json!([1, 2]));
    assert_eq!(person_codec.from_json(&json).unwrap(), person);

    let yaml = person_codec.to_yaml(&person).unwrap();
    assert_eq!(
        person_codec.from_yaml(&yaml).unwrap().get("address"),
        person.get("address")
    );

    let from_xml = person_codec
        .from_xml("<Person><name>Ada</name></Person>")
        .unwrap();
    assert_eq!(from_xml.get("address"), person.get("address"));
    assert_eq!(from_xml.get("previous"), person.get("previous"));
    let xml = person_codec.to_xml(&person).unwrap();
    assert!(
        xml.contains("<address><city>Paris</city><zip>75001</zip><country>FR</country></address>"),
        "{xml}"
    );
    assert_eq!(person_codec.from_xml(&xml).unwrap(), person);
}

#[test]
fn mixed_content_preserves_interleaved_order_roundtrip() {
    let runtime = load_runtime(&executable_fixture("mixed.lml"));
    let codec = runtime.codec("Paragraph").unwrap();
    let xml = "<p>Hello <em>big</em> world <em>again</em>!</p>";
    let paragraph = codec.from_xml(xml).unwrap();

    let texts: Vec<&str> = paragraph
        .get("text")
        .and_then(ModelValue::as_list)
        .unwrap()
        .iter()
        .filter_map(ModelValue::as_str)
        .collect();
    assert_eq!(texts, vec!["Hello ", " world ", "!"]);
    let emphasis = paragraph
        .get("emphasis")
        .and_then(ModelValue::as_list)
        .unwrap();
    assert_eq!(emphasis.len(), 2);
    assert_eq!(
        emphasis[0]
            .as_instance()
            .unwrap()
            .get("text")
            .and_then(ModelValue::as_str),
        Some("big")
    );
    assert_eq!(
        emphasis[1]
            .as_instance()
            .unwrap()
            .get("text")
            .and_then(ModelValue::as_str),
        Some("again")
    );

    assert_eq!(codec.to_xml(&paragraph).unwrap(), xml);
    assert_eq!(
        codec.from_xml(&codec.to_xml(&paragraph).unwrap()).unwrap(),
        paragraph
    );

    let json = codec.to_json(&paragraph).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        parsed["text"],
        serde_json::json!(["Hello ", " world ", "!"])
    );
    assert_eq!(parsed["emphasis"][1]["text"], "again");

    // mixed_content requires the map_content attribute to be a collection.
    let bad = load_runtime(
        "class Bad {\n  attribute text, String\n}\nmapping xml Bad {\n  element \"bad\"\n  mixed_content\n  map_content text\n}\n",
    );
    let error = bad.codec("Bad").unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Validation);
    assert!(error.message.contains("mixed_content"), "{}", error.message);
}

#[test]
fn namespace_emission_preserves_prefixed_spellings() {
    let runtime = load_runtime(&executable_fixture("prefixed.lml"));
    let codec = runtime.codec("Container").unwrap();

    let prefixed = r#"<ali:ali-container xmlns:ali="http://www.niso.org/schemas/ali/1.0/"><ali:free_to_read start_date="2014-01-01" end_date="2014-12-31"/></ali:ali-container>"#;
    let container = codec.from_xml(prefixed).unwrap();
    assert_eq!(codec.to_xml(&container).unwrap(), prefixed);

    let default_form = r#"<ali-container xmlns="http://www.niso.org/schemas/ali/1.0/"><free_to_read start_date="2014-01-01" end_date="2014-12-31"/></ali-container>"#;
    let from_default = codec.from_xml(default_form).unwrap();
    assert_eq!(
        from_default.get("free_to_read"),
        container.get("free_to_read")
    );
    assert_eq!(codec.to_xml(&from_default).unwrap(), default_form);

    // A fresh instance uses the default xmlns form (Ruby semantics).
    let fresh = codec
        .from_json(r#"{"free_to_read":[{"start_date":"2014-01-01","end_date":"2014-12-31"}]}"#)
        .unwrap();
    assert_eq!(codec.to_xml(&fresh).unwrap(), default_form);
}

#[test]
fn map_content_value_map_parsing_and_execution() {
    let source = executable_fixture("value_map.lml");
    let document = lutaml_rs::lml::parse_lml(&source).unwrap();
    let canonical = lutaml_rs::lml::format_canonical(&document);
    assert!(canonical.contains("value_map"), "{canonical}");
    let reparsed = lutaml_rs::lml::parse_lml(&canonical).unwrap();
    assert_eq!(lutaml_rs::lml::format_canonical(&reparsed), canonical);
    let transfer_xml = lutaml_rs::lml::to_xml(&document).unwrap();
    let back = lutaml_rs::lml::from_xml(&transfer_xml).unwrap();
    assert_eq!(lutaml_rs::lml::format_canonical(&back), canonical);
    let transfer_json = lutaml_rs::lml::to_json(&document).unwrap();
    let back_json = lutaml_rs::lml::from_json(&transfer_json).unwrap();
    assert_eq!(lutaml_rs::lml::format_canonical(&back_json), canonical);

    let runtime = load_runtime(&source);

    let location = runtime.codec("Location").unwrap();
    let empty = location.from_xml(r#"<location type="x"/>"#).unwrap();
    assert_eq!(empty.get("value"), Some(&ModelValue::Null));
    assert_eq!(location.to_xml(&empty).unwrap(), r#"<location type="x"/>"#);
    let filled = location
        .from_xml(r#"<location type="x">4.0</location>"#)
        .unwrap();
    assert_eq!(
        filled.get("value").and_then(ModelValue::as_str),
        Some("4.0")
    );
    assert_eq!(
        location.to_xml(&filled).unwrap(),
        r#"<location type="x">4.0</location>"#
    );
    let from_map = location
        .from_map(&BTreeMap::from([(
            "type".to_owned(),
            ModelValue::string("whole"),
        )]))
        .unwrap();
    assert_eq!(
        location.to_xml(&from_map).unwrap(),
        r#"<location type="whole"/>"#
    );

    // from: { empty: :empty } hydrates an empty element to an empty string
    // instead of nil.
    let spot = runtime.codec("Spot").unwrap();
    let empty_spot = spot.from_xml(r#"<spot type="x"/>"#).unwrap();
    assert_eq!(
        empty_spot.get("label").and_then(ModelValue::as_str),
        Some("")
    );
    let text_spot = spot.from_xml(r#"<spot type="x">hello</spot>"#).unwrap();
    assert_eq!(
        text_spot.get("label").and_then(ModelValue::as_str),
        Some("hello")
    );
    assert_eq!(
        spot.to_xml(&text_spot).unwrap(),
        r#"<spot type="x">hello</spot>"#
    );

    // from: { empty: :omitted } leaves the attribute absent.
    let hidden = runtime.codec("Hidden").unwrap();
    let empty_hidden = hidden.from_xml(r#"<hidden type="x"/>"#).unwrap();
    assert!(empty_hidden.get("label").is_none(), "{empty_hidden:?}");
    let hidden_from_map = hidden
        .from_map(&BTreeMap::from([(
            "type".to_owned(),
            ModelValue::string("y"),
        )]))
        .unwrap();
    assert_eq!(
        hidden.to_xml(&hidden_from_map).unwrap(),
        r#"<hidden type="y"/>"#
    );
}

#[test]
fn xml_spelling_rows_round_trip_in_the_lml_executor() {
    let rows = vec![
        XmlRow {
            kind: XmlRowKind::Spelling,
            attribute: Some("name".into()),
            spelling: vec!["name".into(), "alias".into()],
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..Default::default()
        },
        XmlRow {
            kind: XmlRowKind::Spelling,
            attribute: Some("items".into()),
            spelling: vec!["item".into()],
            collection: true,
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..Default::default()
        },
        XmlRow {
            kind: XmlRowKind::Spelling,
            attribute: Some("items".into()),
            spelling: vec!["entry".into()],
            collection: true,
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..Default::default()
        },
    ];
    let mut graph = PlanGraph::new();
    graph.insert(
        "s",
        Plan::xml("ParitySpell", None, rows, None).with_root("s"),
    );
    let mut classes = BTreeMap::new();
    classes.insert(
        "s".to_string(),
        XmlPlanClass {
            element: "s".into(),
            namespace: None,
            attributes: Vec::new(),
            render_nil: BTreeSet::new(),
            mixed_content: false,
            value_maps: BTreeMap::new(),
        },
    );
    let plan = XmlPlanSet { graph, classes };
    let input = "<s><alias>n</alias><entry>e1</entry><item>i1</item><entry>e2</entry></s>";
    let document = XmlExecutor::new().hydrate(&plan, "s", input).unwrap();
    assert_eq!(
        document
            .root_node()
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("n")
    );
    let items: Vec<_> = document
        .root_node()
        .value("items")
        .and_then(HydratedValue::as_array)
        .unwrap()
        .iter()
        .map(HydratedValue::as_text)
        .collect();
    assert_eq!(items, vec![Some("i1"), Some("e1"), Some("e2")]);
    let emitted = XmlExecutor::new().emit(&plan, "s", &document).unwrap();
    assert_eq!(
        emitted,
        "<s><name>n</name><item>i1</item><item>e1</item><item>e2</item></s>"
    );
}

#[test]
fn deep_xml_plan_execution_is_heap_bounded() {
    let mut graph = PlanGraph::new();
    let rows = vec![
        XmlRow {
            kind: XmlRowKind::Scalar,
            attribute: Some("name".into()),
            spelling: vec!["name".into()],
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..Default::default()
        },
        XmlRow {
            kind: XmlRowKind::Nested,
            attribute: Some("child".into()),
            spelling: vec!["child".into()],
            plan: Some("node".into()),
            ..Default::default()
        },
    ];
    graph.insert("node", Plan::xml("Node", None, rows, None));
    let mut classes = BTreeMap::new();
    classes.insert(
        "node".to_string(),
        XmlPlanClass {
            element: "node".into(),
            namespace: None,
            attributes: Vec::new(),
            render_nil: BTreeSet::new(),
            mixed_content: false,
            value_maps: BTreeMap::new(),
        },
    );
    let plan = XmlPlanSet { graph, classes };
    let depth = 20_000usize;
    let mut xml = String::from("<node>");
    for _ in 0..depth {
        xml.push_str("<name>n</name><child>");
    }
    xml.push_str("<name>leaf</name>");
    for _ in 0..depth {
        xml.push_str("</child>");
    }
    xml.push_str("</node>");

    let executor = XmlExecutor::new();
    let document = executor.hydrate(&plan, "node", &xml).unwrap();
    assert_eq!(document.nodes.len(), depth + 1);
    let mut id = document.root;
    let mut hops = 0usize;
    while let Some(FieldValue::Value(HydratedValue::Model(next))) = document.node(id).field("child")
    {
        id = *next;
        hops += 1;
    }
    assert_eq!(hops, depth);
    assert_eq!(
        document
            .node(id)
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("leaf")
    );
    let emitted = executor.emit(&plan, "node", &document).unwrap();
    assert_eq!(emitted, xml);
}

#[test]
fn lml_codec_xml_execution_is_deep_safe() {
    let runtime = load_runtime(&executable_fixture("recursive.lml"));
    let codec = runtime.codec("Node").unwrap();
    let depth = 20_000usize;
    let mut xml = String::from("<node>");
    for _ in 0..depth {
        xml.push_str("<name>n</name><child>");
    }
    xml.push_str("<name>leaf</name>");
    for _ in 0..depth {
        xml.push_str("</child>");
    }
    xml.push_str("</node>");

    let instance = codec.from_xml(&xml).unwrap();
    let mut current = &instance;
    let mut hops = 0usize;
    while let Some(ModelValue::Instance(next)) = current.get("child") {
        current = next;
        hops += 1;
    }
    assert_eq!(hops, depth);
    assert_eq!(
        current.get("name").and_then(ModelValue::as_str),
        Some("leaf")
    );
    assert_eq!(codec.to_xml(&instance).unwrap(), xml);
    codec.validate(&instance).unwrap();
}
