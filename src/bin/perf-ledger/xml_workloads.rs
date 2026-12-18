//! XML-feature workloads (built only with `--features xml`).
//!
//! The plan executor's XML lane is still a row vocabulary, not an executable
//! plan engine, so this lane measures the XML feature surfaces that exist:
//! the pinned moxml-rs batch binding parse/walk and build/serialize paths over
//! the generated expressir-shaped XML fixture.

use crate::fixtures::{load_fixture_bytes, EXPRESSIR_XML};
use crate::ledger::{sha256_tagged, FixtureRecord};
use crate::workloads::Workload;
use lutaml_rs::xml::moxml_binding::moxml::document::{ElementSpec, QName};
use lutaml_rs::xml::moxml_binding::{self, XmlElement};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::rc::Rc;

const MODEL_ID: &str = "Expressir::Repository";
const EXPECTED_XML_ELEMENTS: usize = 10510;

#[derive(Clone, Copy, Debug, Default)]
struct WalkStats {
    elements: usize,
    attributes: usize,
    text_chars: usize,
}

fn walk(element: &XmlElement<'_>, stats: &mut WalkStats) {
    stats.elements += 1;
    stats.attributes += element.attributes().len();
    stats.text_chars += element.text().chars().count();
    for child in element.children() {
        walk(&child, stats);
    }
}

fn parse_root(xml: &[u8]) -> Result<(moxml_binding::Doc, WalkStats, String), String> {
    let doc = moxml_binding::parse(MODEL_ID, xml).map_err(|e| e.to_string())?;
    let root = XmlElement::new(&doc, 0);
    let mut stats = WalkStats::default();
    walk(&root, &mut stats);
    if root.local_name() != "repository" {
        return Err(format!(
            "xml root is {}, expected repository",
            root.local_name()
        ));
    }
    let schema_name = root
        .child("schemas", None)
        .and_then(|schemas| schemas.child("schema", None))
        .and_then(|schema| schema.child("name", None))
        .map(|name| name.text())
        .unwrap_or_default();
    if schema_name != "Schema_00" {
        return Err(format!(
            "xml first schema name is {schema_name:?}, expected \"Schema_00\""
        ));
    }
    Ok((doc, stats, schema_name))
}

fn element_spec(element: &XmlElement<'_>) -> ElementSpec {
    let mut spec = ElementSpec::new(QName::local(element.local_name()));
    for attribute in element.attributes() {
        spec = spec.attr(QName::local(attribute.local), attribute.value);
    }
    let children = element.children();
    if children.is_empty() {
        let text = element.text();
        if !text.is_empty() {
            spec = spec.text(&text);
        }
    } else {
        for child in &children {
            spec = spec.child(element_spec(child));
        }
    }
    spec
}

fn stats_digest(label: &str, stats: WalkStats, sample: &str) -> String {
    let summary = format!(
        "{label}:{}:{}:{}:{sample}\n",
        stats.elements, stats.attributes, stats.text_chars
    );
    sha256_tagged(summary.as_bytes())
}

pub fn add_workloads(
    workloads: &mut Vec<Workload>,
    fixtures: &mut BTreeMap<String, FixtureRecord>,
) -> Result<(), String> {
    let (xml_bytes, record) = load_fixture_bytes(EXPRESSIR_XML)?;
    fixtures.insert("expressir_kv_xml".into(), record);
    let xml_bytes = Rc::new(xml_bytes);

    // Validate the fixture before registering workloads.
    let (_, stats, _) = parse_root(&xml_bytes)?;
    if stats.elements != EXPECTED_XML_ELEMENTS {
        return Err(format!(
            "xml fixture has {} elements, expected {EXPECTED_XML_ELEMENTS}",
            stats.elements
        ));
    }

    let (build_doc, build_stats, _) = parse_root(&xml_bytes)?;
    let root = XmlElement::new(&build_doc, 0);
    let root_spec = Rc::new(element_spec(&root));

    workloads.push(Workload {
        name: "xml.moxml.parse_walk",
        group: "xml",
        lane: "xml",
        description: "moxml binding parse over the expressir XML fixture plus XmlElement walk",
        execute: {
            let xml = Rc::clone(&xml_bytes);
            Box::new(move || {
                let doc = moxml_binding::parse(MODEL_ID, &xml).expect("xml parse must succeed");
                let root = XmlElement::new(&doc, 0);
                let mut stats = WalkStats::default();
                walk(&root, &mut stats);
                black_box(stats);
            })
        },
        verify: {
            let xml = Rc::clone(&xml_bytes);
            Box::new(move || {
                let (_, stats, sample) = parse_root(&xml)?;
                if stats.elements != EXPECTED_XML_ELEMENTS {
                    return Err("xml parse element count changed".into());
                }
                Ok(stats_digest("parse_walk", stats, &sample))
            })
        },
    });

    workloads.push(Workload {
        name: "xml.moxml.build_to_xml",
        group: "xml",
        lane: "xml",
        description: "moxml binding ElementSpec build and serialize over the expressir XML fixture",
        execute: {
            let spec = Rc::clone(&root_spec);
            Box::new(move || {
                let out = moxml_binding::to_xml(MODEL_ID, (*spec).clone())
                    .expect("xml build must succeed");
                black_box(&out);
            })
        },
        verify: {
            let spec = Rc::clone(&root_spec);
            let expected_stats = build_stats;
            Box::new(move || {
                let out = moxml_binding::to_xml(MODEL_ID, (*spec).clone())
                    .map_err(|e| format!("xml build: {e}"))?;
                if !out.starts_with("<repository>") || !out.contains("<name>Schema_00</name>") {
                    return Err("xml build output shape changed".into());
                }
                let (doc, stats, sample) =
                    parse_root(out.as_bytes()).map_err(|e| format!("xml rebuild parse: {e}"))?;
                drop(doc);
                if stats.elements != expected_stats.elements {
                    return Err(format!(
                        "xml rebuilt {} elements, expected {}",
                        stats.elements, expected_stats.elements
                    ));
                }
                Ok(stats_digest("build_to_xml", stats, &sample))
            })
        },
    });

    Ok(())
}
