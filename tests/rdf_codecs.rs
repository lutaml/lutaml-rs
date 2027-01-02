//! Generated RDF/linked-data codecs from an LML v2 `mappings.rdf` wire.
#![cfg(feature = "generator")]
#[path = "support/mod.rs"]
mod support;

use lutaml_rs::artifacts::Artifacts;
use lutaml_rs::contracts::{InputFormat, TypeBindings};
use serde_json::json;

fn bundle() -> Vec<u8> {
    let value = json!({
        "lml_bundle": 1,
        "roots": ["Basic@default", "Container@default", "HostParent@default", "Hosted@default"],
        "models": {
            "Basic@default": {
                "lml": 2, "model": "Basic", "register": "default",
                "attributes": [
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "description", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"rdf": {
                    "version": 1,
                    "namespaces": [
                        {"prefix": "skos", "uri": "http://www.w3.org/2004/02/skos/core#"},
                        {"prefix": "ex", "uri": "http://example.org/"}
                    ],
                    "subject": {"template": "http://example.org/{name}"},
                    "types": ["skos:Concept"],
                    "predicates": [
                        {"predicate": "name", "namespace": "ex", "to": "name"},
                        {"predicate": "description", "namespace": "ex", "to": "description"}
                    ]
                }}
            },
            "Child@default": {
                "lml": 2, "model": "Child", "register": "default",
                "attributes": [
                    {"name": "cid", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "label", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"rdf": {
                    "version": 1,
                    "namespaces": [
                        {"prefix": "skos", "uri": "http://www.w3.org/2004/02/skos/core#"},
                        {"prefix": "ex", "uri": "http://example.org/"}
                    ],
                    "subject": {"template": "http://example.org/item/{cid}"},
                    "types": ["skos:Concept"],
                    "predicates": [
                        {"predicate": "prefLabel", "namespace": "skos", "to": "label"}
                    ]
                }}
            },
            "Container@default": {
                "lml": 2, "model": "Container", "register": "default",
                "attributes": [
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "children", "type": {"kind": "model", "id": "Child@default"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"rdf": {
                    "version": 1,
                    "namespaces": [
                        {"prefix": "skos", "uri": "http://www.w3.org/2004/02/skos/core#"},
                        {"prefix": "ex", "uri": "http://example.org/"}
                    ],
                    "subject": {"template": "http://example.org/group/{name}"},
                    "types": ["skos:Collection"],
                    "predicates": [
                        {"predicate": "prefLabel", "namespace": "skos", "to": "name"}
                    ],
                    "members": [
                        {"attr": "children", "link": {"predicate": "member", "namespace": "skos"}}
                    ]
                }}
            },
            "Hosted@default": {
                "lml": 2, "model": "Hosted", "register": "default",
                "attributes": [
                    {"name": "code", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"rdf": {
                    "version": 1,
                    "namespaces": [{"prefix": "ex", "uri": "http://example.org/"}],
                    "subject": {"host": "subject"},
                    "types": ["ex:Thing"],
                    "predicates": [
                        {"predicate": "notation", "namespace": "ex", "to": "code"}
                    ]
                }}
            },
            "HostParent@default": {
                "lml": 2, "model": "HostParent", "register": "default",
                "attributes": [
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "children", "type": {"kind": "model", "id": "Child@default"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"rdf": {
                    "version": 1,
                    "namespaces": [
                        {"prefix": "skos", "uri": "http://www.w3.org/2004/02/skos/core#"},
                        {"prefix": "ex", "uri": "http://example.org/"}
                    ],
                    "subject": {"template": "http://example.org/group/{name}"},
                    "types": ["skos:Collection"],
                    "predicates": [
                        {"predicate": "prefLabel", "namespace": "skos", "to": "name"}
                    ],
                    "members": [
                        {"attr": "children", "link": {"host": "link"}}
                    ]
                }}
            }
        },
        "value_types": {},
        "capabilities": ["rdf"]
    });
    serde_json::to_vec(&value).unwrap()
}

const TAIL: &str = r##"
use rdf_codecs::*;
use models::*;
use serde_json::{json, Value};

fn presence(text: &str) -> Presence<String> {
    Presence::Value(text.to_owned())
}

fn child(cid: &str, label: &str) -> Box<Child> {
    let mut value = Child::default();
    value.cid = presence(cid);
    value.label = presence(label);
    Box::new(value)
}

#[test]
fn generated_jsonld_codecs_match_ruby_bytes() {
    let basic = Basic {
        name: presence("test"),
        description: presence("A test concept"),
    };
    let jsonld = write_Basic_jsonld(&basic).unwrap();
    assert_eq!(
        jsonld,
        r#"{"@context":{"skos":"http://www.w3.org/2004/02/skos/core#","ex":"http://example.org/","name":"http://example.org/name","description":"http://example.org/description"},"@type":"skos:Concept","@id":"http://example.org/test","name":"test","description":"A test concept"}"#
    );
    let reread = read_Basic_jsonld(&jsonld).unwrap();
    assert_eq!(reread.name, basic.name);
    assert_eq!(reread.description, basic.description);

    let pretty = write_Basic_jsonld_with_options(
        &basic,
        &lutaml_rs::json_options::JsonGeneratorOptions::pretty(),
    )
    .unwrap();
    assert_eq!(
        pretty,
        "{\n  \"@context\": {\n    \"skos\": \"http://www.w3.org/2004/02/skos/core#\",\n    \"ex\": \"http://example.org/\",\n    \"name\": \"http://example.org/name\",\n    \"description\": \"http://example.org/description\"\n  },\n  \"@type\": \"skos:Concept\",\n  \"@id\": \"http://example.org/test\",\n  \"name\": \"test\",\n  \"description\": \"A test concept\"\n}"
    );

    // A read document with `@graph` uses the first resource.
    let graph_input = r#"{"@context":{"ex":"http://example.org/"},"@graph":[{"@type":"skos:Concept","name":"from_graph","description":"one"}]}"#;
    let from_graph = read_Basic_jsonld(graph_input).unwrap();
    assert_eq!(from_graph.name, presence("from_graph"));
    assert_eq!(from_graph.description, presence("one"));
}

#[test]
fn generated_jsonld_graph_and_yamlld_match_ruby() {
    let child_a = child("a", "Alpha");
    let child_b = child("b", "Beta");
    let container = Container {
        name: presence("grp1"),
        children: Presence::Value(vec![child_a, child_b]),
    };
    let jsonld = write_Container_jsonld(&container).unwrap();
    let parsed: Value = serde_json::from_str(&jsonld).unwrap();
    assert_eq!(
        parsed["@context"]["member"],
        json!({"@id": "http://www.w3.org/2004/02/skos/core#member", "@type": "@id"})
    );
    assert_eq!(parsed["@graph"].as_array().unwrap().len(), 3);
    assert_eq!(parsed["@graph"][0]["@id"], "http://example.org/group/grp1");
    assert_eq!(
        parsed["@graph"][0]["member"],
        json!([
            {"@id": "http://example.org/item/a"},
            {"@id": "http://example.org/item/b"}
        ])
    );
    assert_eq!(parsed["@graph"][1]["prefLabel"], "Alpha");
    let reread = read_Container_jsonld(&jsonld).unwrap();
    assert_eq!(reread.name, presence("grp1"));
    assert_eq!(
        reread.children,
        Presence::Absent,
        "Ruby from_jsonld does not populate member collections"
    );

    let yaml = write_Container_yamlld(&container).unwrap();
    assert_eq!(
        lutaml_rs::yamlld::parse(&yaml).unwrap(),
        parsed,
        "YAML-LD carries the same data model as JSON-LD"
    );
    let reread_yaml = read_Container_yamlld(&yaml).unwrap();
    assert_eq!(reread_yaml.name, presence("grp1"));
    let indented = write_Container_yamlld_with_options(
        &container,
        &lutaml_rs::yamlld::YamlLdOptions {
            indentation: 4,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        lutaml_rs::yamlld::parse(&indented).unwrap(),
        parsed,
        "indentation keeps the YAML-LD data model"
    );
    assert!(
        indented.contains("\n    skos: http://www.w3.org/2004/02/skos/core#"),
        "indentation4 bytes: {indented}"
    );
    let canonical = write_Container_yamlld_with_options(
        &container,
        &lutaml_rs::yamlld::YamlLdOptions {
            canonical: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        lutaml_rs::yamlld::parse(&canonical).unwrap(),
        parsed,
        "canonical keeps the YAML-LD data model"
    );
    assert!(
        canonical.starts_with("---\n{\n  ? \"@context\""),
        "canonical bytes: {canonical}"
    );
}

#[test]
fn generated_turtle_codecs_round_trip() {
    let basic = Basic {
        name: presence("test"),
        description: presence("A test concept"),
    };
    let turtle = write_Basic_turtle(&basic).unwrap();
    assert!(turtle.contains("@prefix skos: <http://www.w3.org/2004/02/skos/core#> ."));
    assert!(turtle.contains("ex:name \"test\""));
    let reread = read_Basic_turtle(&turtle).unwrap();
    assert_eq!(reread.name, presence("test"));
    assert_eq!(reread.description, presence("A test concept"));

    let child = child("a", "Alpha");
    let child_turtle = write_Child_turtle(&child).unwrap();
    let child_reread = read_Child_turtle(&child_turtle).unwrap();
    assert_eq!(
        child_reread.cid,
        Presence::Absent,
        "Ruby from_turtle fills predicate attributes only; cid is a subject-template member"
    );
    assert_eq!(child_reread.label, presence("Alpha"));

    // Ruby's lenient Turtle adapter returns an empty graph for invalid text;
    // the generated reader builds a default instance rather than failing.
    let empty = read_Basic_turtle("not valid turtle !!!").unwrap();
    assert_eq!(empty.name, Presence::Absent);
}

#[test]
fn generated_host_bindings_are_trusted_and_unbound_calls_refuse() {
    let hosted = Hosted {
        code: presence("abc"),
    };
    let error = write_Hosted_jsonld(&hosted).unwrap_err();
    assert_eq!(error.refusal_clause(), Some("format.rdf.host-binding"));
    let bindings = lutaml_rs::rdf::RdfHostBindings::new().subject("subject", |instance| {
        let code: String = instance["code"].as_str().unwrap().chars().rev().collect();
        format!("http://example.org/{code}")
    });
    let jsonld = write_Hosted_jsonld_with_bindings(&hosted, &bindings).unwrap();
    let parsed: Value = serde_json::from_str(&jsonld).unwrap();
    assert_eq!(parsed["@id"], "http://example.org/cba");
    let reread = read_Hosted_jsonld_with_bindings(&jsonld, &bindings).unwrap();
    assert_eq!(reread.code, presence("abc"));

    let parent = HostParent {
        name: presence("g"),
        children: Presence::Value(vec![child("a", "Alpha")]),
    };
    // JSON-LD member references never resolve the linking predicate (Ruby's
    // LinkedDataTransform uses the attribute-name member key and child
    // subjects), so the unbound call still renders the graph.
    let jsonld = write_HostParent_jsonld(&parent).unwrap();
    let parsed: Value = serde_json::from_str(&jsonld).unwrap();
    assert_eq!(
        parsed["@graph"][0]["children"],
        json!([{"@id": "http://example.org/item/a"}])
    );
    // Turtle resolves the linking predicate through the trusted binding and
    // refuses when it is unbound.
    let error = write_HostParent_turtle(&parent).unwrap_err();
    assert_eq!(error.refusal_clause(), Some("format.rdf.host-binding"));
    let links = lutaml_rs::rdf::RdfHostBindings::new().member_link("link", |_| {
        "skos:member".to_owned()
    });
    let turtle = write_HostParent_turtle_with_bindings(&parent, &links).unwrap();
    assert!(turtle.contains("skos:member"));
}
"##;

#[test]
fn generated_rdf_codecs_match_ruby_semantics() {
    let bytes = bundle();
    let snapshot = lutaml_rs::lml::load(&bytes, InputFormat::Json).unwrap();
    let artifacts = Artifacts::generate_with(&snapshot, &TypeBindings::new()).unwrap();
    assert!(artifacts.files.contains_key("rdf_codecs.rs"));
    for capability in ["rdf", "jsonld", "yamlld", "turtle"] {
        assert!(
            artifacts
                .manifest
                .capabilities
                .contains(&capability.to_owned()),
            "manifest capability {capability}"
        );
    }
    // The generated consumer pins its own lutaml-rs feature set; enable
    // `yaml` so the generated YAML-LD options entry point exercises yeptris.
    let run = support::run_consumer(
        "rdf-codecs-consumer",
        &bytes,
        &[],
        TAIL,
        "\"yaml\"",
        &TypeBindings::new(),
    );
    assert!(
        run.stdout.contains("test result: ok"),
        "generated RDF codec consumer tests failed:\n{}",
        run.stdout
    );
}
