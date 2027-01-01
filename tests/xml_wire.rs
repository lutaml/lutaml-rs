//! XML portable wire contracts: raw rules, processing-instruction mappings,
//! namespace-class metadata, document-state serialization and the named
//! refusal boundaries around them.
#![cfg(feature = "xml")]
use lutaml_rs::contracts::*;
use lutaml_rs::lml;
use lutaml_rs::portable::PortableDeclaration;
use lutaml_rs::xml::moxml_binding::XmlDocumentState;
use serde_json::{json, Value};

fn attr(name: &str, ty: &str, collection: bool) -> Value {
    json!({"name": name, "type": {"kind": "builtin", "name": ty}, "required": false,
        "collection": if collection { json!({"min": 0, "max": null}) } else { json!(false) },
        "default": {"present": false}, "initialize_empty": false})
}

fn model(name: &str, attributes: Vec<Value>, xml: Value) -> Value {
    json!({"lml": 2, "model": name, "register": "default", "attributes": attributes,
        "mappings": {"xml": xml}})
}

fn bundle(model_id: &str, model: Value) -> Value {
    json!({"lml_bundle": 1, "roots": [model_id], "models": {model_id: model},
        "value_types": {}, "capabilities": ["xml"]})
}

fn load_ok(value: &Value) -> lml::Snapshot {
    lml::load(&serde_json::to_vec(value).unwrap(), InputFormat::Json)
        .unwrap_or_else(|error| panic!("expected valid document, got {error:?}"))
}

fn load_error(value: &Value) -> Box<ContractError> {
    lml::load(&serde_json::to_vec(value).unwrap(), InputFormat::Json).unwrap_err()
}

fn base_xml(rules: Value) -> Value {
    json!({"root": {"element": "doc"}, "rules": rules})
}

#[test]
fn raw_rule_wire_deserializes_bool_and_string_modes() {
    let raw = serde_json::from_value::<XmlRule>(json!({
        "kind": "element", "name": ["svg"], "to": "svg_data", "raw": true
    }))
    .unwrap();
    assert_eq!(raw.raw, Some(XmlRawMode::Element));
    let content = serde_json::from_value::<XmlRule>(json!({
        "kind": "element", "name": ["payload"], "to": "payload", "raw": "content"
    }))
    .unwrap();
    assert_eq!(content.raw, Some(XmlRawMode::Content));
    let absent = serde_json::from_value::<XmlRule>(json!({
        "kind": "element", "name": ["plain"], "to": "plain", "raw": false
    }))
    .unwrap();
    assert_eq!(absent.raw, None);
    assert_eq!(serde_json::to_value(&raw).unwrap()["raw"], json!("element"));
    let error = serde_json::from_value::<XmlRule>(json!({
        "kind": "element", "name": ["svg"], "to": "svg_data", "raw": "outer"
    }))
    .unwrap_err();
    assert!(error.to_string().contains("raw must be"), "{error}");
}

#[test]
fn new_xml_wire_fields_validate_and_round_trip() {
    let document = bundle(
        "Doc@default",
        model(
            "Doc",
            vec![
                attr("name", "string", false),
                attr("svg", "string", false),
                attr("payload", "string", false),
                attr("rest", "string", false),
                attr("settings", "hash", false),
                attr("notes", "string", true),
            ],
            {
                let mut xml = base_xml(json!([
                    {"kind": "attribute", "name": ["id"], "to": "name"},
                    {"kind": "element", "name": ["svg"], "to": "svg", "raw": "element"},
                    {"kind": "element", "name": ["payload"], "to": "payload", "raw": "content"},
                ]));
                xml["namespace"] = json!({
                    "mode": "uri", "uri": "urn:doc", "prefix": "d",
                    "schema_location": "urn:doc doc.xsd",
                    "element_form_default": "qualified",
                    "attribute_form_default": "qualified"
                });
                xml["processing_instructions"] = json!([
                    {"target": "rfc", "to": "settings"},
                    {"target": "notes", "to": "notes"}
                ]);
                xml["raw"] = json!({"to": "rest"});
                xml
            },
        ),
    );
    let snapshot = load_ok(&document);
    let canonical = snapshot.canonical_json();
    for token in [
        "\"raw\":\"element\"",
        "\"raw\":\"content\"",
        "\"processing_instructions\":[{\"target\":\"rfc\",\"to\":\"settings\"},{\"target\":\"notes\",\"to\":\"notes\"}]",
        "\"schema_location\":\"urn:doc doc.xsd\"",
        "\"element_form_default\":\"qualified\"",
        "\"attribute_form_default\":\"qualified\"",
        "\"raw\":{\"to\":\"rest\"}",
    ] {
        assert!(canonical.contains(token), "missing {token} in {canonical}");
    }
    let parsed = snapshot.bundle().unwrap();
    let xml = parsed.models["Doc@default"].mappings.xml.as_ref().unwrap();
    assert_eq!(xml.rules[1].raw, Some(XmlRawMode::Element));
    assert_eq!(xml.processing_instructions().len(), 2);
    assert_eq!(xml.raw_mapping().unwrap().to, "rest");
    assert_eq!(
        xml.namespace,
        Namespace::Uri {
            uri: "urn:doc".into(),
            prefix: Some("d".into()),
        }
    );
    let metadata = xml.namespace_metadata().expect("namespace metadata");
    assert_eq!(metadata.schema_location.as_deref(), Some("urn:doc doc.xsd"));
    assert_eq!(
        metadata.element_form_default,
        Some(XmlFormDefault::Qualified)
    );
    assert_eq!(
        metadata.attribute_form_default,
        Some(XmlFormDefault::Qualified)
    );
}

#[test]
fn invalid_raw_pi_and_namespace_metadata_declarations_refuse() {
    // raw on an attribute rule.
    let error = load_error(&bundle(
        "Raw@default",
        model(
            "Raw",
            vec![attr("svg", "string", false)],
            base_xml(json!([
                {"kind": "attribute", "name": ["svg"], "to": "svg", "raw": "element"}
            ])),
        ),
    ));
    assert!(
        error.detail.as_deref().unwrap().contains("raw applies"),
        "{error:?}"
    );
    // raw combined with custom hooks.
    let error = load_error(&bundle(
        "Raw@default",
        model(
            "Raw",
            vec![attr("svg", "string", false)],
            base_xml(json!([
                {"kind": "element", "name": ["svg"], "to": "svg", "raw": "element",
                    "custom": {"to": "write_svg"}}
            ])),
        ),
    ));
    assert!(
        error
            .detail
            .as_deref()
            .unwrap()
            .contains("raw cannot be combined"),
        "{error:?}"
    );
    // raw rule on a non-string attribute.
    let error = load_error(&bundle(
        "Raw@default",
        model(
            "Raw",
            vec![attr("n", "integer", false)],
            base_xml(json!([
                {"kind": "element", "name": ["n"], "to": "n", "raw": "content"}
            ])),
        ),
    ));
    assert!(
        error.detail.as_deref().unwrap().contains("raw"),
        "{error:?}"
    );
    // map_all target must be a scalar string.
    let error = load_error(&bundle(
        "Raw@default",
        model("Raw", vec![attr("n", "integer", false)], {
            let mut xml = base_xml(json!([]));
            xml["raw"] = json!({"to": "n"});
            xml
        }),
    ));
    assert!(
        error
            .detail
            .as_deref()
            .unwrap()
            .contains("raw mapping target"),
        "{error:?}"
    );
    // processing instruction target cannot be xml.
    let error = load_error(&bundle(
        "Pi@default",
        model("Pi", vec![attr("settings", "hash", false)], {
            let mut xml = base_xml(json!([]));
            xml["processing_instructions"] = json!([{"target": "xml", "to": "settings"}]);
            xml
        }),
    ));
    assert!(
        error
            .detail
            .as_deref()
            .unwrap()
            .contains("processing instruction"),
        "{error:?}"
    );
    // processing instruction target must be a hash or a string collection.
    let error = load_error(&bundle(
        "Pi@default",
        model("Pi", vec![attr("settings", "string", false)], {
            let mut xml = base_xml(json!([]));
            xml["processing_instructions"] = json!([{"target": "rfc", "to": "settings"}]);
            xml
        }),
    ));
    assert!(
        error
            .detail
            .as_deref()
            .unwrap()
            .contains("processing instruction"),
        "{error:?}"
    );
    // namespace metadata is mapping-level only.
    let error = load_error(&bundle(
        "Ns@default",
        model(
            "Ns",
            vec![attr("a", "string", false)],
            base_xml(json!([
                {"kind": "element", "name": ["a"], "to": "a",
                    "namespace": {"mode": "uri", "uri": "urn:a", "prefix": "a",
                        "element_form_default": "qualified"}}
            ])),
        ),
    ));
    assert!(
        error
            .detail
            .as_deref()
            .unwrap()
            .contains("mapping namespace only"),
        "{error:?}"
    );
    // empty schema_location and invalid form default.
    for (namespace, expected) in [
        (
            json!({"mode": "uri", "uri": "urn:x", "schema_location": ""}),
            "schema_location",
        ),
        (
            json!({"mode": "uri", "uri": "urn:x", "element_form_default": "always"}),
            "element_form_default",
        ),
    ] {
        let mut xml = base_xml(json!([]));
        xml["namespace"] = namespace;
        let error = load_error(&bundle("Ns@default", model("Ns", vec![], xml)));
        assert!(
            error.detail.as_deref().unwrap().contains(expected),
            "{error:?}"
        );
    }
    // Key-value mappings reject namespace metadata too.
    let error = load_error(&json!({
        "lml_bundle": 1,
        "roots": ["K@default"],
        "models": {"K@default": {
            "lml": 2, "model": "K", "register": "default",
            "attributes": [attr("v", "string", false)],
            "mappings": {"json": {"rules": [{"key": ["v"], "to": "v"}],
                "namespace": {"mode": "uri", "uri": "urn:x", "schema_location": "x.xsd"}}}
        }},
        "value_types": {}, "capabilities": ["json"]
    }));
    assert!(
        error
            .detail
            .as_deref()
            .unwrap()
            .contains("mapping namespace only"),
        "{error:?}"
    );
}

#[test]
fn neutral_plan_lane_refuses_new_xml_metadata_by_name() {
    for edit in [
        |xml: &mut Value| xml["rules"][0]["raw"] = json!("element"),
        |xml: &mut Value| xml["processing_instructions"] = json!([{"target": "rfc", "to": "h"}]),
        |xml: &mut Value| xml["raw"] = json!({"to": "s"}),
        |xml: &mut Value| {
            xml["namespace"] = json!({"mode": "uri", "uri": "urn:x", "schema_location": "x.xsd"})
        },
    ] {
        let mut xml = base_xml(json!([{"kind": "element", "name": ["a"], "to": "s"}]));
        edit(&mut xml);
        let document = bundle(
            "Meta@default",
            model(
                "Meta",
                vec![attr("s", "string", false), attr("h", "hash", false)],
                xml,
            ),
        );
        let snapshot = load_ok(&document);
        let declaration = PortableDeclaration::from_bundle(&snapshot.bundle().unwrap()).unwrap();
        let error = declaration
            .plan_graph(lutaml_rs::plan::PlanFormat::Xml)
            .unwrap_err();
        assert_eq!(error.refusal_clause(), Some("xml.plan-lane"), "{error:?}");
    }
}

#[test]
fn document_state_round_trips_through_the_public_contract() {
    let state: XmlDocumentState = serde_json::from_value(json!({
        "declaration": {"version": "1.0", "encoding": "UTF-8", "standalone": "yes"},
        "doctype": {"name": "doc", "system_id": "doc.dtd"},
        "prolog": [
            {"kind": "comment", "text": " before "},
            {"kind": "processing_instruction", "target": "pi", "data": "data"}
        ],
        "epilog": [{"kind": "comment", "text": " after "}],
        "schema_location": {"prefix": "xsi", "value": "urn:x x.xsd"}
    }))
    .unwrap();
    assert_eq!(state.declaration.as_ref().unwrap().version, "1.0");
    assert_eq!(state.prolog.len(), 2);
    assert_eq!(
        serde_json::to_value(&state).unwrap()["epilog"][0]["kind"],
        json!("comment")
    );
    let empty: XmlDocumentState = serde_json::from_value(json!({})).unwrap();
    assert_eq!(empty, XmlDocumentState::default());
    assert_eq!(serde_json::to_value(&empty).unwrap(), json!({}));
}

#[test]
fn pseudo_attribute_parser_matches_ruby_split_semantics() {
    use lutaml_rs::xml::moxml_binding::parse_pseudo_attributes as parse;
    assert_eq!(
        parse("strict=\"yes\""),
        vec![("strict".into(), "yes".into())]
    );
    assert_eq!(
        parse("toc=\"yes\" oxy-markup=\"no\""),
        vec![
            ("toc".into(), "yes".into()),
            ("oxy-markup".into(), "no".into())
        ]
    );
    assert_eq!(parse("strict='yes'"), vec![("strict".into(), "yes".into())]);
    assert_eq!(parse("data"), Vec::<(String, String)>::new());
    assert_eq!(
        parse("a=\"1\"b=\"2\""),
        vec![("a".into(), "1".into()), ("b".into(), "2".into())]
    );
    assert_eq!(parse("a=\"1\" a=\"2\""), vec![("a".into(), "2".into())]);
    assert_eq!(parse(" a=\"1\" "), vec![("a".into(), "1".into())]);
    assert_eq!(parse("a=\"1\" x = \"2\""), vec![("a".into(), "1".into())]);
}

#[test]
fn prefix_override_options_refuse_with_a_named_clause() {
    use lutaml_rs::xml::moxml_binding::moxml::document::{
        Document, ElementSpec, QName, SerializeOptions,
    };
    use lutaml_rs::xml::moxml_binding::{to_xml_with_options, XmlSerializeOptions};
    let _ = (Document::parse, SerializeOptions::default);
    let root = ElementSpec::new(QName::local("doc"));
    for options in [
        json!({"prefix": false}),
        json!({"prefix": "ex"}),
        json!({"prefix": "default"}),
        json!({"use_prefix": false}),
    ] {
        let options: XmlSerializeOptions = serde_json::from_value(options).unwrap();
        let error = to_xml_with_options("Doc@default", root.clone(), &options).unwrap_err();
        assert_eq!(
            error.refusal_clause(),
            Some("xml.prefix-override"),
            "{error:?}"
        );
    }
    let ok: XmlSerializeOptions = serde_json::from_value(json!({"prefix": true})).unwrap();
    assert!(to_xml_with_options("Doc@default", root, &ok).is_ok());
}
