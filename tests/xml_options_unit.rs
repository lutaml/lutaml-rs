//! Direct Ruby-generated XML document option oracle over the moxml binding's
//! `to_xml_with_options` (no generated consumer build required).
#![cfg(feature = "xml")]

use lutaml_rs::xml::moxml_binding::moxml::document::{Attribute, ContentSpec, ElementSpec, QName};
use lutaml_rs::xml::moxml_binding::{to_xml_with_options, XmlSerializeOptions};
use serde_json::Value;

const FIXTURE: &str = include_str!("fixtures/xml_document_options/cases.json");

fn leaf(name: &str, text: &str) -> ElementSpec {
    let mut element = ElementSpec::new(QName::local(name));
    element.content.push(ContentSpec::Text(text.to_owned()));
    element
}

fn document() -> ElementSpec {
    let mut root = ElementSpec::new(QName::local("doc"));
    root.attributes
        .push(Attribute::new(QName::local("id"), "7"));
    root.content
        .push(ContentSpec::Element(leaf("title", "Hello & <world>")));
    root.content
        .push(ContentSpec::Element(leaf("body", "café & <text>")));
    let mut child = ElementSpec::new(QName::local("child"));
    child
        .content
        .push(ContentSpec::Element(leaf("label", "inner")));
    root.content.push(ContentSpec::Element(child));
    root
}

#[test]
fn document_options_match_ruby_bytes() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        assert!(case.get("error").is_none(), "{name}: unexpected Ruby error");
        let options: XmlSerializeOptions = serde_json::from_value(case["options"].clone())
            .unwrap_or_else(|error| panic!("{name}: options did not load: {error}"));
        let output = to_xml_with_options("OptDoc@default", document(), &options)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(output, case["output"].as_str().unwrap(), "{name}");
    }
}

#[test]
fn default_options_match_the_generated_writer_contract() {
    let output = to_xml_with_options(
        "OptDoc@default",
        document(),
        &XmlSerializeOptions::default(),
    )
    .unwrap();
    assert_eq!(
        output,
        "<doc id=\"7\">\n  <title>Hello &amp; &lt;world&gt;</title>\n  <body>café &amp; &lt;text&gt;</body>\n  <child>\n    <label>inner</label>\n  </child>\n</doc>"
    );
}
