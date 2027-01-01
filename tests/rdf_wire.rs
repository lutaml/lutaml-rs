//! LML v2 `mappings.rdf` wire contract: validation, refusal clauses and
//! runtime declaration conversion.
use lutaml_rs::contracts::*;
use lutaml_rs::lml;
use lutaml_rs::portable::PortableDeclaration;
use lutaml_rs::rdf::{self, RdfHostBindings, RdfMapping, RdfModel};
use serde_json::{json, Value};

const SKOS: &str = "http://www.w3.org/2004/02/skos/core#";

fn bundle() -> Value {
    json!({
        "lml_bundle": 1,
        "roots": ["Concept@default"],
        "models": {
            "Concept@default": {
                "lml": 2,
                "model": "Concept",
                "register": "default",
                "attributes": [
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "code", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "tags", "type": {"kind": "builtin", "name": "string"},
                     "collection": {"min": 0, "max": null}},
                    {"name": "children", "type": {"kind": "model", "id": "Child@default"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {
                    "rdf": {
                        "version": 1,
                        "namespaces": [
                            {"prefix": "skos", "uri": SKOS},
                            {"prefix": "ex", "uri": "http://example.org/"}
                        ],
                        "subject": {"template": "http://example.org/concept/{name}"},
                        "types": ["skos:Concept"],
                        "predicates": [
                            {"predicate": "prefLabel", "namespace": "skos", "to": "name", "kind": "plain"},
                            {"predicate": "notation", "namespace": "skos", "to": "code", "lang_tagged": true}
                        ],
                        "members": [
                            {"attr": "children", "link": {"predicate": "member", "namespace": "skos"}},
                            {"attr": "tags"}
                        ],
                        "context": {
                            "vocab": "http://example.org/ns/",
                            "language": "en",
                            "base": "http://example.org/",
                            "terms": [
                                {"name": "date", "id": "http://example.org/date", "type": "xsd:date",
                                 "container": "language", "language": "en", "reverse": true}
                            ]
                        }
                    }
                }
            },
            "Child@default": {
                "lml": 2,
                "model": "Child",
                "register": "default",
                "attributes": [
                    {"name": "cid", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {
                    "rdf": {
                        "version": 1,
                        "namespaces": [{"prefix": "skos", "uri": SKOS}],
                        "subject": {"template": "http://example.org/item/{cid}"},
                        "types": ["skos:Concept"],
                        "predicates": [
                            {"predicate": "prefLabel", "namespace": "skos", "to": "cid"}
                        ]
                    }
                }
            }
        },
        "value_types": {},
        "capabilities": ["rdf"]
    })
}

fn load_value(value: &Value) -> ContractResult<lml::Snapshot> {
    lml::load(&serde_json::to_vec(value).unwrap(), InputFormat::Json)
}

fn refusal(
    mutate: impl FnOnce(&mut Value),
    reason: ErrorReason,
    location: &str,
) -> Box<ContractError> {
    let mut value = bundle();
    mutate(&mut value);
    let error = load_value(&value).expect_err("expected refusal");
    assert_eq!(error.reason, reason, "{error:?}");
    assert_eq!(error.location, location, "{error:?}");
    assert_eq!(error.format.as_deref(), Some("rdf"), "{error:?}");
    assert_eq!(
        error.model_id.as_deref(),
        Some("Concept@default"),
        "{error:?}"
    );
    error
}

#[test]
fn valid_rdf_wire_loads_materializes_and_preserves_the_declaration() {
    let value = bundle();
    let snapshot = load_value(&value).unwrap();
    let loaded = snapshot.bundle().unwrap();
    assert_eq!(loaded.capabilities, vec!["rdf".to_owned()]);
    let declaration = loaded.models["Concept@default"]
        .mappings
        .rdf
        .as_ref()
        .unwrap();
    assert_eq!(declaration.version, RDF_MAPPING_VERSION);
    assert_eq!(declaration.namespaces.len(), 2);
    assert_eq!(
        declaration.subject.as_ref().unwrap().template.as_deref(),
        Some("http://example.org/concept/{name}")
    );
    assert_eq!(declaration.types, vec!["skos:Concept".to_owned()]);
    assert_eq!(declaration.predicates.len(), 2);
    assert_eq!(declaration.predicates[1].lang_tagged, Some(true));
    assert_eq!(declaration.members.len(), 2);
    assert_eq!(
        declaration.members[0].link,
        Some(RdfMemberLinkDeclaration::Spec(RdfMemberLinkSpec {
            predicate: Some("member".into()),
            namespace: Some("skos".into()),
            namespace_uri: None,
            host: None,
        }))
    );
    assert_eq!(declaration.members[1].link, None);
    let context = declaration.context.as_ref().unwrap();
    assert_eq!(context.vocab.as_deref(), Some("http://example.org/ns/"));
    assert_eq!(context.terms[0].term_type.as_deref(), Some("xsd:date"));

    // The portable importer materializes the declaration and keeps the
    // RDF mapping on the model document.
    let text = serde_json::to_string(&value).unwrap();
    let portable = PortableDeclaration::load_json(&text).unwrap();
    let materialized = portable.materialize().unwrap();
    assert!(materialized.models["Concept@default"]
        .mappings
        .rdf
        .is_some());
    assert_eq!(
        portable.bundle().models["Concept@default"]
            .mappings
            .rdf
            .as_ref()
            .unwrap()
            .types,
        vec!["skos:Concept".to_owned()]
    );

    // The declaration converts to the runtime mapping with Ruby rule kinds.
    let rdf = RdfMapping::from_declaration(declaration).unwrap();
    assert_eq!(
        rdf.namespaces.resolve_compact_iri("skos:Concept"),
        format!("{SKOS}Concept")
    );
    assert_eq!(
        rdf.subject.as_deref(),
        Some("http://example.org/concept/{name}")
    );
    assert_eq!(rdf.predicates[0].kind, rdf::PredicateKind::Plain);
    assert_eq!(rdf.predicates[1].kind, rdf::PredicateKind::LangTagged);
    assert_eq!(
        rdf.predicates[1].uri(),
        "http://www.w3.org/2004/02/skos/core#notation"
    );
    assert!(rdf.members[0].linked());
    assert_eq!(rdf.members[0].member_key(), "member");
    assert!(!rdf.members[1].linked());
    assert_eq!(rdf.members[1].member_key(), "tags");
    assert_eq!(rdf.context.vocab(), Some("http://example.org/ns/"));
    assert_eq!(
        rdf.context.resolve("date"),
        Some("http://example.org/date".into())
    );
    assert_eq!(
        rdf.context.resolve("unknown"),
        Some("http://example.org/ns/unknown".into())
    );
}

#[test]
fn rdf_wire_versions_and_structure_refuse_by_name() {
    let mut missing_version = bundle();
    missing_version["models"]["Concept@default"]["mappings"]["rdf"]
        .as_object_mut()
        .unwrap()
        .remove("version");
    let error = load_value(&missing_version).unwrap_err();
    assert_eq!(error.reason, ErrorReason::InvalidDocument, "{error:?}");
    assert_eq!(
        error.location,
        "/models/Concept@default/mappings/rdf/version"
    );

    let error = refusal(
        |value| value["models"]["Concept@default"]["mappings"]["rdf"]["version"] = json!(2),
        ErrorReason::UnsupportedVersion,
        "/models/Concept@default/mappings/rdf/version",
    );
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("RDF mapping version"));

    let error = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["subject"] =
                json!({"template": "http://example.org/{name}", "host": "subject"});
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/subject",
    );
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("both template and host"));

    refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["subject"] =
                json!({"template": "http://example.org/{missing}"});
        },
        ErrorReason::DanglingReference,
        "/models/Concept@default/mappings/rdf/subject/template",
    );
    refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["subject"] =
                json!({"template": "http://example.org/{name"});
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/subject/template",
    );
    refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["subject"] =
                json!({"host": "not an identifier"});
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/subject/host",
    );

    // Predicate namespace/target/flag rules.
    refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["predicates"][0]["to"] =
                json!("missing");
        },
        ErrorReason::DanglingReference,
        "/models/Concept@default/mappings/rdf/predicates/0/to",
    );
    refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["predicates"][0]["namespace"] =
                json!("missing");
        },
        ErrorReason::DanglingReference,
        "/models/Concept@default/mappings/rdf/predicates/0/namespace",
    );
    let error = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["predicates"][0]
                ["uri_reference"] = json!(true);
            value["models"]["Concept@default"]["mappings"]["rdf"]["predicates"][0]["lang_tagged"] =
                json!(true);
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/predicates/0",
    );
    assert_eq!(
        error.detail.as_deref(),
        Some("lang_tagged and uri_reference are mutually exclusive")
    );
    let error = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["predicates"][0]["kind"] =
                json!("plain");
            value["models"]["Concept@default"]["mappings"]["rdf"]["predicates"][0]
                ["uri_reference"] = json!(true);
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/predicates/0",
    );
    assert_eq!(
        error.detail.as_deref(),
        Some("predicate kind conflicts with lang_tagged/uri_reference")
    );
    refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["predicates"][0]["kind"] =
                json!("weird");
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/predicates/0/kind",
    );

    // Duplicate prefix with a different URI conflicts like NamespaceSet.
    let error = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["namespaces"]
                .as_array_mut()
                .unwrap()
                .push(json!({"prefix": "skos", "uri": "http://other.org/"}));
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/namespaces/2/prefix",
    );
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("Prefix 'skos' conflicts"));

    // Member rules: attribute target, static predicate namespace, exclusivity.
    refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["members"][0]["attr"] =
                json!("missing");
        },
        ErrorReason::DanglingReference,
        "/models/Concept@default/mappings/rdf/members/0/attr",
    );
    let error = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["members"][0]["link"] =
                json!({"predicate": "member"});
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/members/0/link",
    );
    assert_eq!(
        error.detail.as_deref(),
        Some("namespace is required when predicate_name is provided")
    );
    let error = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["members"][0]["link"] =
                json!({"predicate": "member", "namespace": "skos", "host": "link"});
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/members/0/link",
    );
    assert_eq!(
        error.detail.as_deref(),
        Some("predicate_name and link are mutually exclusive")
    );
    refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["members"][0]["link"] =
                json!({"predicate": "member", "namespace": "missing"});
        },
        ErrorReason::DanglingReference,
        "/models/Concept@default/mappings/rdf/members/0/link/namespace",
    );

    // Context term transforms.
    let error = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["context"]["terms"][0]
                ["container"] = json!("@language");
        },
        ErrorReason::InvalidDocument,
        "/models/Concept@default/mappings/rdf/context/terms/0/container",
    );
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("bare term-container"));

    // RDF mappings live under the single `rdf` key, not per-format keys.
    let mut per_format = bundle();
    per_format["models"]["Concept@default"]["mappings"]["jsonld"] = json!({});
    let error = load_value(&per_format).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedFormat, "{error:?}");
    assert_eq!(error.location, "/models/Concept@default/mappings/jsonld");
    assert_eq!(error.format.as_deref(), Some("jsonld"));
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("declared once under mappings.rdf"));
}

#[test]
fn rdf_wire_executable_procs_refuse_with_the_host_binding_clause() {
    let subject = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["subject"] =
                json!({"proc": "->(m) { \"http://example.org/#{m.name}\" }"});
        },
        ErrorReason::UnsupportedMapping,
        "/models/Concept@default/mappings/rdf/subject/proc",
    );
    assert_eq!(subject.refusal_clause(), Some("format.rdf.host-binding"));
    assert!(subject
        .detail
        .as_deref()
        .unwrap()
        .contains("refused clause format.rdf.host-binding:"));

    let link = refusal(
        |value| {
            value["models"]["Concept@default"]["mappings"]["rdf"]["members"][0]["link"] =
                json!({"lambda": "->(m) { \"skos:member\" }"});
        },
        ErrorReason::UnsupportedMapping,
        "/models/Concept@default/mappings/rdf/members/0/link/lambda",
    );
    assert_eq!(link.refusal_clause(), Some("format.rdf.host-binding"));

    // Named host bindings are accepted declarations; they refuse only at
    // runtime until the embedder installs the binding.
    let mut hosted = bundle();
    hosted["models"]["Concept@default"]["mappings"]["rdf"]["subject"] = json!({"host": "subject"});
    hosted["models"]["Concept@default"]["mappings"]["rdf"]["members"][0]["link"] =
        json!({"host": "member_link"});
    let loaded = load_value(&hosted).unwrap().bundle().unwrap();
    let declaration = loaded.models["Concept@default"]
        .mappings
        .rdf
        .as_ref()
        .unwrap();
    let child = RdfModel::from_declaration(
        loaded.models["Child@default"]
            .mappings
            .rdf
            .as_ref()
            .unwrap(),
    )
    .unwrap();
    let model = RdfModel::from_declaration(declaration)
        .unwrap()
        .collection("children")
        .with_member("children", child);
    assert_eq!(model.mapping.subject_host.as_deref(), Some("subject"));
    assert_eq!(
        model.mapping.members[0].link_host.as_deref(),
        Some("member_link")
    );
    let attrs = json!({
        "name": "test",
        "children": [{"cid": "a"}, {"cid": "b"}]
    });
    let unbound = rdf::model_to_data(&attrs, &model).unwrap_err();
    assert_eq!(unbound.refusal_clause(), Some("format.rdf.host-binding"));

    let bindings = RdfHostBindings::new()
        .subject("subject", |instance| {
            format!(
                "http://example.org/concept/{}",
                instance["name"].as_str().unwrap()
            )
        })
        .member_link("member_link", |_| "skos:member".to_owned());
    let data = rdf::model_to_data_with_bindings(&attrs, &model, &bindings).unwrap();
    assert_eq!(
        data["@graph"][0]["@id"],
        json!("http://example.org/concept/test")
    );
    // A host-bound link keeps the attribute name as the JSON-LD member key
    // (Ruby MemberRule#member_key for a Proc link); Turtle resolves the
    // binding to the skos:member predicate.
    assert_eq!(
        data["@graph"][0]["children"],
        json!([
            {"@id": "http://example.org/item/a"},
            {"@id": "http://example.org/item/b"}
        ])
    );
    let turtle =
        lutaml_rs::turtle::model_to_turtle_with_bindings(&attrs, &model, &bindings).unwrap();
    assert!(turtle.contains("skos:member"));
    let unbound_turtle = lutaml_rs::turtle::model_to_turtle(&attrs, &model).unwrap_err();
    assert_eq!(
        unbound_turtle.refusal_clause(),
        Some("format.rdf.host-binding")
    );
}

#[test]
fn rdf_wire_requires_the_rdf_capability() {
    let mut value = bundle();
    value["capabilities"] = json!(["json"]);
    let error = load_value(&value).unwrap_err();
    assert_eq!(error.reason, ErrorReason::CapabilityMissing, "{error:?}");
    assert_eq!(error.location, "/models/Concept@default/mappings/rdf");
    assert_eq!(error.model_id.as_deref(), Some("Concept@default"));
}
