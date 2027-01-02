//! Ruby-generated RDF/JSON-LD/YAML-LD/Turtle oracle
//! (`tests/fixtures/rdf_parity/generate.rb`).

use lutaml_rs::contracts::{
    RdfContextDeclaration, RdfMappingDeclaration, RdfMemberDeclaration, RdfMemberLinkDeclaration,
    RdfMemberLinkSpec, RdfNamespaceDeclaration, RdfPredicateDeclaration, RdfPredicateKind,
    RdfSubjectDeclaration, RDF_MAPPING_VERSION,
};
use lutaml_rs::json_options::JsonGeneratorOptions;
use lutaml_rs::jsonld;
use lutaml_rs::rdf::{
    self, Context, MemberRule, Namespace, NamespaceSet, PredicateRule, RdfHostBindings, RdfMapping,
    RdfModel, TermDefinition, XSD_BOOLEAN, XSD_DOUBLE, XSD_INTEGER,
};
use lutaml_rs::turtle::{self, Graph, Term, XSD_DECIMAL};
use serde_json::{json, Value};

const FIXTURE: &str = include_str!("fixtures/rdf_parity/cases.json");
const SKOS: &str = "http://www.w3.org/2004/02/skos/core#";
const EX: &str = "http://example.org/";
const DCTERMS: &str = "http://purl.org/dc/terms/";

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn ns(prefix: &str) -> Namespace {
    match prefix {
        "skos" => Namespace::new(SKOS, "skos"),
        "ex" => Namespace::new(EX, "ex"),
        "dcterms" => Namespace::new(DCTERMS, "dcterms"),
        other => panic!("unknown namespace {other}"),
    }
}

fn model(
    namespaces: &[&str],
    subject: Option<&str>,
    types: &[&str],
    predicates: Vec<PredicateRule>,
    members: Vec<(MemberRule, RdfModel)>,
) -> RdfModel {
    let mut mapping = RdfMapping::default();
    for prefix in namespaces {
        mapping.namespace(ns(prefix)).unwrap();
    }
    mapping.subject = subject.map(str::to_owned);
    mapping.types = types.iter().map(|value| (*value).to_owned()).collect();
    mapping.predicates = predicates;
    mapping.members = members.iter().map(|(rule, _)| rule.clone()).collect();
    let mut model = RdfModel::new(mapping);
    for (rule, child) in members {
        model.member_models.insert(rule.attr_name.clone(), child);
    }
    model
}

fn child_model() -> RdfModel {
    model(
        &["skos", "ex"],
        Some("http://example.org/item/{cid}"),
        &["skos:Concept"],
        vec![PredicateRule::new("prefLabel", SKOS, "label")],
        vec![],
    )
}

fn graph_child_model() -> RdfModel {
    model(
        &["ex"],
        None,
        &["ex:Item"],
        vec![
            PredicateRule::new("notation", EX, "code"),
            PredicateRule::new("prefLabel", EX, "name"),
        ],
        vec![],
    )
}

fn transform_model(name: &str) -> Option<RdfModel> {
    Some(match name {
        "basic" | "basic_nil" | "empty_string" => model(
            &["skos", "ex"],
            Some("http://example.org/{name}"),
            &["skos:Concept"],
            vec![
                PredicateRule::new("name", EX, "name"),
                PredicateRule::new("description", EX, "description"),
            ],
            vec![],
        ),
        "minimal" => model(
            &["skos"],
            None,
            &[],
            vec![PredicateRule::new("notation", SKOS, "value")],
            vec![],
        ),
        "typed" => model(
            &["skos"],
            Some("http://example.org/1"),
            &["skos:Concept"],
            vec![
                PredicateRule::new("prefLabel", SKOS, "label"),
                PredicateRule::new("notation", SKOS, "count"),
                PredicateRule::new("note", SKOS, "active"),
            ],
            vec![],
        ),
        "collection" | "empty_collection" => model(
            &["skos"],
            Some("http://example.org/1"),
            &["skos:Concept"],
            vec![PredicateRule::new("notation", SKOS, "tags")],
            vec![],
        )
        .collection("tags"),
        "uri_ref" | "uri_ref_full" => model(
            &["skos", "ex"],
            Some("http://example.org/{name}"),
            &["skos:Concept"],
            vec![
                PredicateRule::new("name", EX, "name"),
                PredicateRule::new("related", SKOS, "related").uri_reference(),
            ],
            vec![],
        )
        .collection("related"),
        "uri_ref_single" => model(
            &["skos", "ex"],
            Some("http://example.org/{name}"),
            &["skos:Concept"],
            vec![
                PredicateRule::new("name", EX, "name"),
                PredicateRule::new("related", SKOS, "link").uri_reference(),
            ],
            vec![],
        ),
        "multi_type" => model(
            &["skos", "dcterms"],
            Some("http://example.org/{name}"),
            &["skos:Concept", "dcterms:Agent"],
            vec![PredicateRule::new("name", EX, "name")],
            vec![],
        ),
        "full_uri_type" => model(
            &["skos"],
            Some("http://example.org/{name}"),
            &["http://example.org/MyType"],
            vec![PredicateRule::new("prefLabel", SKOS, "name")],
            vec![],
        ),
        "no_type" => model(
            &["skos"],
            Some("http://example.org/{name}"),
            &[],
            vec![PredicateRule::new("prefLabel", SKOS, "name")],
            vec![],
        ),
        "lang_tagged" => model(
            &["skos"],
            Some("http://example.org/{name}"),
            &["skos:Concept"],
            vec![PredicateRule::new("prefLabel", SKOS, "name").lang_tagged()],
            vec![],
        ),
        "turtle_spec" | "turtle_escapes" => model(
            &["skos", "dcterms"],
            Some("http://example.org/concept/{code}"),
            &["skos:Concept"],
            vec![
                PredicateRule::new("prefLabel", SKOS, "name").lang_tagged(),
                PredicateRule::new("definition", SKOS, "description"),
                PredicateRule::new("notation", SKOS, "code"),
            ],
            vec![],
        ),
        "members" => model(
            &["skos", "ex"],
            Some("http://example.org/group/{name}"),
            &["skos:Collection"],
            vec![PredicateRule::new("prefLabel", SKOS, "name")],
            vec![(
                MemberRule::new("children").with_predicate("member", SKOS),
                child_model(),
            )],
        )
        .collection("children"),
        "link_members" => model(
            &["skos", "ex"],
            Some("http://example.org/group/{name}"),
            &["skos:Collection"],
            vec![PredicateRule::new("prefLabel", SKOS, "name")],
            vec![(
                MemberRule::new("children").with_link("skos:member"),
                child_model(),
            )],
        )
        .collection("children"),
        "graph_container" => model(
            &["ex"],
            Some("http://example.org/container/{id}"),
            &["ex:Container"],
            vec![PredicateRule::new("prefLabel", EX, "id")],
            vec![(MemberRule::new("items"), graph_child_model())],
        )
        .collection("items"),
        "float" => model(
            &["ex"],
            Some("http://example.org/1"),
            &["ex:Thing"],
            vec![PredicateRule::new("price", EX, "price")],
            vec![],
        ),
        "subject_scalars" => model(
            &["ex"],
            Some("http://example.org/{code}/{count}/{active}/{note}"),
            &["ex:Thing"],
            vec![PredicateRule::new("notation", EX, "code")],
            vec![],
        ),
        "member_no_subject" => {
            let child = model(
                &["skos"],
                None,
                &["skos:Concept"],
                vec![PredicateRule::new("prefLabel", SKOS, "label")],
                vec![],
            );
            model(
                &["skos", "ex"],
                Some("http://example.org/group/{name}"),
                &["skos:Collection"],
                vec![PredicateRule::new("prefLabel", SKOS, "name")],
                vec![(
                    MemberRule::new("children").with_predicate("member", SKOS),
                    child,
                )],
            )
            .collection("children")
        }
        "recursive" => {
            let leaf = model(
                &["ex"],
                Some("http://example.org/leaf/{lid}"),
                &["ex:Leaf"],
                vec![PredicateRule::new("name", EX, "value")],
                vec![],
            );
            let mid = model(
                &["skos", "ex"],
                Some("http://example.org/mid/{mid}"),
                &["skos:Concept"],
                vec![PredicateRule::new("prefLabel", SKOS, "label")],
                vec![(MemberRule::new("leaves").with_link("skos:member"), leaf)],
            )
            .collection("leaves");
            model(
                &["skos"],
                Some("http://example.org/root/{title}"),
                &["skos:Collection"],
                vec![PredicateRule::new("prefLabel", SKOS, "title")],
                vec![(MemberRule::new("mids").with_link("skos:member"), mid)],
            )
            .collection("mids")
        }
        _ => return None,
    })
}

fn no_subject_model() -> RdfModel {
    model(
        &["skos"],
        None,
        &["skos:Concept"],
        vec![PredicateRule::new("prefLabel", SKOS, "name")],
        vec![],
    )
}

#[test]
fn namespace_and_literal_cases_match_ruby() {
    let fixture = fixture();
    for case in fixture["namespace_cases"].as_array().unwrap() {
        let namespaces: Vec<Namespace> = case["namespaces"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                Namespace::new(
                    entry["uri"].as_str().unwrap(),
                    entry["prefix"].as_str().unwrap(),
                )
            })
            .collect();
        let set = NamespaceSet::from_namespaces(namespaces.clone()).unwrap();
        for entry in case["expand"].as_array().unwrap() {
            let input = entry["input"].as_str().unwrap();
            assert_eq!(
                Namespace::resolve_compact_iri(input, &namespaces),
                entry["output"].as_str().unwrap()
            );
            assert_eq!(
                set.resolve_compact_iri(input),
                entry["output"].as_str().unwrap()
            );
        }
        for entry in case["compact"].as_array().unwrap() {
            assert_eq!(
                set.compact(entry["input"].as_str().unwrap()),
                entry["output"].as_str().map(str::to_owned)
            );
        }
    }
    for case in fixture["literal_cases"].as_array().unwrap() {
        let value = case["value"].as_str().unwrap();
        let literal = if let Some(language) = case["language"].as_str() {
            rdf::Literal::with_language(value, language)
        } else if let Some(datatype) = case["datatype"].as_str() {
            rdf::Literal::with_datatype(value, datatype)
        } else {
            rdf::Literal::new(value)
        };
        assert_eq!(literal.to_turtle(), case["turtle"].as_str().unwrap());
        assert_eq!(literal.to_jsonld_term(), case["jsonld"]);
    }
}

fn expected_term(value: &Value) -> Term {
    match value["kind"].as_str().unwrap() {
        "iri" => Term::Iri(value["value"].as_str().unwrap().to_owned()),
        "blank" => Term::Blank(value["value"].as_str().unwrap().to_owned()),
        "literal" => Term::Literal {
            value: value["value"].as_str().unwrap().to_owned(),
            datatype: value["datatype"].as_str().map(str::to_owned),
            language: value["language"].as_str().map(str::to_owned),
        },
        other => panic!("unexpected term kind {other}"),
    }
}

fn triples_from_fixture(value: &Value) -> Vec<(Term, String, Term)> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|triple| {
            (
                expected_term(&triple["subject"]),
                triple["predicate"].as_str().unwrap().to_owned(),
                expected_term(&triple["object"]),
            )
        })
        .collect()
}

fn triples_from_graph(graph: &Graph) -> Vec<(Term, String, Term)> {
    graph
        .triples
        .iter()
        .map(|triple| {
            (
                triple.subject.clone(),
                triple.predicate.clone(),
                triple.object.clone(),
            )
        })
        .collect()
}

fn normalize_literal(term: &Term) -> Term {
    match term {
        Term::Literal {
            value,
            datatype,
            language,
        } => {
            let datatype = match datatype.as_deref() {
                Some("http://www.w3.org/2001/XMLSchema#string")
                | Some("http://www.w3.org/1999/02/22-rdf-syntax-ns#langString") => None,
                other => other.map(str::to_owned),
            };
            // Numeric literal value spaces: Ruby's RDF writer spells an
            // xsd:double as `1.25e1` while our deterministic writer emits a
            // typed `"12.5"^^xsd:double`; RDF equality compares the value.
            let value = if language.is_some() {
                value.clone()
            } else {
                match datatype.as_deref() {
                    Some(XSD_INTEGER) => value
                        .parse::<i64>()
                        .map(|number| number.to_string())
                        .unwrap_or_else(|_| value.clone()),
                    Some(XSD_DOUBLE) | Some(XSD_DECIMAL) => value
                        .parse::<f64>()
                        .map(|number| format!("{:016x}", number.to_bits()))
                        .unwrap_or_else(|_| value.clone()),
                    Some("http://www.w3.org/2001/XMLSchema#float") => value
                        .parse::<f32>()
                        .map(|number| format!("{:08x}", number.to_bits()))
                        .unwrap_or_else(|_| value.clone()),
                    _ => value.clone(),
                }
            };
            Term::Literal {
                value,
                datatype: if language.is_some() { None } else { datatype },
                language: language.clone(),
            }
        }
        other => other.clone(),
    }
}

fn normalize_triples(triples: &[(Term, String, Term)]) -> Vec<(Term, String, Term)> {
    let mut normalized: Vec<_> = triples
        .iter()
        .map(|(subject, predicate, object)| {
            (
                normalize_literal(subject),
                predicate.clone(),
                normalize_literal(object),
            )
        })
        .collect();
    normalized.sort();
    normalized
}

fn graphs_equivalent(expected: &[(Term, String, Term)], actual: &[(Term, String, Term)]) -> bool {
    let blanks = |triples: &[(Term, String, Term)]| -> Vec<String> {
        let mut labels = Vec::new();
        for (subject, _, object) in triples {
            for term in [subject, object] {
                if let Term::Blank(label) = term {
                    if !labels.contains(label) {
                        labels.push(label.clone());
                    }
                }
            }
        }
        labels.sort();
        labels
    };
    let expected_blanks = blanks(expected);
    let actual_blanks = blanks(actual);
    if expected_blanks.len() != actual_blanks.len() {
        return false;
    }
    if expected_blanks.is_empty() {
        return normalize_triples(expected) == normalize_triples(actual);
    }
    let mut permutations: Vec<Vec<usize>> = Vec::new();
    fn permute(current: &mut Vec<usize>, used: &mut Vec<bool>, out: &mut Vec<Vec<usize>>) {
        if current.len() == used.len() {
            out.push(current.clone());
            return;
        }
        for index in 0..used.len() {
            if !used[index] {
                used[index] = true;
                current.push(index);
                permute(current, used, out);
                current.pop();
                used[index] = false;
            }
        }
    }
    let length = expected_blanks.len();
    permute(&mut Vec::new(), &mut vec![false; length], &mut permutations);
    permutations.into_iter().any(|permutation| {
        let renamed: Vec<_> = actual
            .iter()
            .map(|(subject, predicate, object)| {
                let rename = |term: &Term| match term {
                    Term::Blank(label) => {
                        let index = actual_blanks
                            .iter()
                            .position(|candidate| candidate == label)
                            .expect("blank label came from this graph");
                        Term::Blank(expected_blanks[permutation[index]].clone())
                    }
                    other => other.clone(),
                };
                (rename(subject), predicate.clone(), rename(object))
            })
            .collect();
        normalize_triples(expected) == normalize_triples(&renamed)
    })
}

fn object_attrs(expected: &Value, actual: &Value) -> Option<String> {
    let map = expected.as_object()?;
    for (key, value) in map {
        let actual_value = actual.get(key).cloned().unwrap_or(Value::Null);
        if &actual_value != value {
            return Some(format!("{key}: expected {value}, got {actual_value}"));
        }
    }
    None
}

#[test]
fn linked_data_transforms_match_ruby() {
    let fixture = fixture();
    for case in fixture["transforms"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let Some(model) = transform_model(name) else {
            panic!("missing Rust model for {name}");
        };
        let attrs = case["attrs"].clone();
        if case.get("jsonld_error").is_none() {
            let data = rdf::model_to_data(&attrs, &model)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(data, case["jsonld"], "{name}: JSON-LD data");
            let output = jsonld::to_jsonld(&attrs, &model, &JsonGeneratorOptions::default())
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(
                jsonld::parse(&output).unwrap(),
                case["jsonld"],
                "{name}: JSON-LD bytes"
            );
            // Ruby's compact JSON-LD bytes are reproduced exactly.
            assert_eq!(
                output,
                case["jsonld_output"].as_str().unwrap(),
                "{name}: JSON-LD byte parity"
            );
            let from = jsonld::from_jsonld(case["jsonld_output"].as_str().unwrap(), &model)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            if let Some(mismatch) = object_attrs(&case["from_jsonld"], &from) {
                panic!("{name}: from_jsonld {mismatch}");
            }
            let pretty = jsonld::to_jsonld(
                &attrs,
                &model,
                &JsonGeneratorOptions {
                    pretty: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(pretty.contains('\n'), "{name}: pretty");
            #[cfg(feature = "generator")]
            {
                let yaml = lutaml_rs::yamlld::to_yamlld(&attrs, &model)
                    .unwrap_or_else(|error| panic!("{name}: {error}"));
                assert_eq!(
                    lutaml_rs::yamlld::parse(&yaml).unwrap(),
                    case["yamlld"],
                    "{name}: YAML-LD data"
                );
                // The yeptris/Psych-compatible block emitter reproduces Ruby
                // Psych's YAML-LD bytes exactly.
                #[cfg(feature = "yaml")]
                assert_eq!(
                    yaml,
                    case["yamlld_output"].as_str().unwrap(),
                    "{name}: YAML-LD byte parity"
                );
                #[cfg(not(feature = "yaml"))]
                {
                    // Without the yaml feature the serde_yaml fallback keeps
                    // the same data model; its bytes are a documented boundary.
                    let _ = &case["yamlld_output"];
                }
                let from_yaml =
                    lutaml_rs::yamlld::from_yamlld(case["yamlld_output"].as_str().unwrap(), &model)
                        .unwrap_or_else(|error| panic!("{name}: {error}"));
                if let Some(mismatch) = object_attrs(&case["from_yamlld"], &from_yaml) {
                    panic!("{name}: from_yamlld {mismatch}");
                }
            }
        }
        if let Some(error) = case.get("turtle_error") {
            let expected = error.as_str().unwrap();
            let actual = turtle::model_to_turtle(&attrs, &model)
                .expect_err("expected Turtle mapping error")
                .to_string();
            assert!(
                expected.contains(&actual),
                "{name}: expected {expected:?} to contain {actual:?}"
            );
        } else if case.get("turtle_output").is_some() {
            let output = turtle::model_to_turtle(&attrs, &model)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            let parsed = turtle::parse_strict(&output).unwrap_or_else(|error| {
                panic!("{name}: our Turtle failed to parse: {error}\n{output}")
            });
            let expected = triples_from_fixture(&case["turtle_graph"]);
            let actual = triples_from_graph(&parsed);
            assert!(
                graphs_equivalent(&expected, &actual),
                "{name}: our graph differs\nexpected: {expected:?}\nactual: {actual:?}\noutput: {output}"
            );
            let ruby_graph = turtle::parse_strict(case["turtle_output"].as_str().unwrap())
                .unwrap_or_else(|error| {
                    panic!(
                        "{name}: Ruby Turtle failed to parse: {error}\n{}",
                        case["turtle_output"]
                    )
                });
            assert!(
                graphs_equivalent(&expected, &triples_from_graph(&ruby_graph)),
                "{name}: Ruby graph"
            );
            let read = turtle::data_to_model(&ruby_graph, &model).unwrap();
            if let Some(mismatch) = object_attrs(&case["turtle_read"], &read) {
                panic!("{name}: turtle_read {mismatch}");
            }
            let read_own = turtle::data_to_model(&parsed, &model).unwrap();
            if let Some(mismatch) = object_attrs(&case["turtle_read"], &read_own) {
                panic!("{name}: turtle_read own output {mismatch}");
            }
        }
    }
}

#[test]
fn turtle_missing_subject_and_adapter_cases_match_ruby() {
    let fixture = fixture();
    let attrs = json!({"name": "test"});
    let error = turtle::model_to_turtle(&attrs, &no_subject_model())
        .expect_err("missing subject must error")
        .to_string();
    assert!(fixture["no_subject_turtle"]["error"]
        .as_str()
        .unwrap()
        .contains(&error));
    let cases = &fixture["turtle_parse_cases"];
    let graph = turtle::parse_strict(cases["valid"]["input"].as_str().unwrap()).unwrap();
    let expected = triples_from_fixture(&cases["valid"]["graph"]);
    assert!(graphs_equivalent(&expected, &triples_from_graph(&graph)));
    assert_eq!(graph.len(), 2);
    assert_eq!(
        turtle::parse(cases["invalid_lenient"]["input"].as_str().unwrap()).len(),
        cases["invalid_lenient"]["count"].as_u64().unwrap() as usize
    );
    assert!(turtle::parse_strict(cases["invalid_lenient"]["input"].as_str().unwrap()).is_err());
    assert_eq!(
        turtle::Adapter::to_turtle_string(cases["string_passthrough"]["input"].as_str().unwrap()),
        cases["string_passthrough"]["output"].as_str().unwrap()
    );
}

#[test]
fn from_cases_match_ruby() {
    let fixture = fixture();
    let from = &fixture["from_cases"];
    let basic = transform_model("basic").unwrap();
    let jsonld_attrs =
        jsonld::from_jsonld(from["jsonld_basic"]["input"].as_str().unwrap(), &basic).unwrap();
    if let Some(mismatch) = object_attrs(&from["jsonld_basic"]["attrs"], &jsonld_attrs) {
        panic!("jsonld_basic {mismatch}");
    }
    let graph_attrs =
        jsonld::from_jsonld(from["jsonld_graph"]["input"].as_str().unwrap(), &basic).unwrap();
    if let Some(mismatch) = object_attrs(&from["jsonld_graph"]["attrs"], &graph_attrs) {
        panic!("jsonld_graph {mismatch}");
    }
    let lang = transform_model("lang_tagged").unwrap();
    let lang_attrs =
        jsonld::from_jsonld(from["jsonld_lang_tagged"]["input"].as_str().unwrap(), &lang).unwrap();
    if let Some(mismatch) = object_attrs(&from["jsonld_lang_tagged"]["attrs"], &lang_attrs) {
        panic!("jsonld_lang_tagged {mismatch}");
    }
    let turtle_spec = transform_model("turtle_spec").unwrap();
    let graph = turtle::parse_strict(from["turtle_basic"]["input"].as_str().unwrap()).unwrap();
    let turtle_attrs = turtle::data_to_model(&graph, &turtle_spec).unwrap();
    if let Some(mismatch) = object_attrs(&from["turtle_basic"]["attrs"], &turtle_attrs) {
        panic!("turtle_basic {mismatch}");
    }
    let container = transform_model("graph_container").unwrap();
    let graph =
        turtle::parse_strict(from["turtle_graph_container"]["input"].as_str().unwrap()).unwrap();
    let container_attrs = turtle::data_to_model(&graph, &container).unwrap();
    if let Some(mismatch) = object_attrs(&from["turtle_graph_container"]["attrs"], &container_attrs)
    {
        panic!("turtle_graph_container {mismatch}");
    }
    // Sanity-check the literal datatype constants used by the transform.
    assert_eq!(XSD_INTEGER, "http://www.w3.org/2001/XMLSchema#integer");
    assert_eq!(XSD_BOOLEAN, "http://www.w3.org/2001/XMLSchema#boolean");
}

// ---- Term transforms, wire declaration conversion and host boundaries ------

fn fixture_transform_attrs(fixture: &Value, name: &str) -> Value {
    fixture["transforms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .unwrap_or_else(|| panic!("missing transform fixture {name}"))["attrs"]
        .clone()
}

fn skos_namespace() -> RdfNamespaceDeclaration {
    RdfNamespaceDeclaration {
        prefix: "skos".into(),
        uri: SKOS.into(),
    }
}

fn ex_namespace() -> RdfNamespaceDeclaration {
    RdfNamespaceDeclaration {
        prefix: "ex".into(),
        uri: EX.into(),
    }
}

#[test]
fn context_and_term_definitions_match_ruby() {
    let fixture = fixture();
    for case in fixture["context_cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let mut context = Context::new();
        match name {
            "empty" => {}
            "full" => {
                context.prefix(&Namespace::new(SKOS, "skos"));
                context.set_vocab("http://example.org/ns/");
                context.set_language("en");
                context.set_base("http://example.org/");
                context.term(TermDefinition::new("name").id("http://example.org/name"));
                context.term(
                    TermDefinition::new("date")
                        .id("http://example.org/date")
                        .term_type("xsd:date"),
                );
                context.term(
                    TermDefinition::new("labels")
                        .id("http://example.org/labels")
                        .container("language"),
                );
                context.term(
                    TermDefinition::new("title")
                        .id("http://example.org/title")
                        .language("en"),
                );
                context.term(
                    TermDefinition::new("parent")
                        .id("http://example.org/parent")
                        .reverse(true),
                );
            }
            "replacement" => {
                context.prefix(&Namespace::new(SKOS, "skos"));
                context.term(TermDefinition::new("name").id("http://example.org/name"));
                context.term(
                    TermDefinition::new("name")
                        .id("http://example.org/renamed")
                        .term_type("xsd:string"),
                );
            }
            other => panic!("unknown context fixture {other}"),
        }
        assert_eq!(
            Value::Object(context.to_hash()),
            case["to_hash"],
            "{name}: Context#to_hash"
        );
        for (term, expected) in case["resolve"].as_object().unwrap() {
            let actual = context
                .resolve(term)
                .map(Value::String)
                .unwrap_or(Value::Null);
            assert_eq!(&actual, expected, "{name}: resolve {term}");
        }
    }
    for case in fixture["term_definition_cases"].as_array().unwrap() {
        let spec = &case["this"];
        let mut definition = TermDefinition::new(spec["name"].as_str().unwrap());
        if let Some(id) = spec.get("id").and_then(Value::as_str) {
            definition = definition.id(id);
        }
        if let Some(term_type) = spec.get("type").and_then(Value::as_str) {
            definition = definition.term_type(term_type);
        }
        if let Some(container) = spec.get("container").and_then(Value::as_str) {
            definition = definition.container(container);
        }
        if let Some(language) = spec.get("language").and_then(Value::as_str) {
            definition = definition.language(language);
        }
        if spec
            .get("reverse")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            definition = definition.reverse(true);
        }
        assert_eq!(
            Value::Object(definition.to_context_hash()),
            case["to_context_hash"],
            "{}: TermDefinition#to_context_hash",
            spec["name"]
        );
    }
}

fn declaration_with_predicate(predicate: RdfPredicateDeclaration) -> RdfMappingDeclaration {
    RdfMappingDeclaration {
        version: RDF_MAPPING_VERSION,
        namespaces: vec![skos_namespace()],
        subject: None,
        types: Vec::new(),
        predicates: vec![predicate],
        members: Vec::new(),
        context: None,
    }
}

#[test]
fn mapping_construction_errors_match_ruby() {
    let fixture = fixture();
    let errors: std::collections::BTreeMap<String, String> = fixture["mapping_error_cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| {
            (
                case["name"].as_str().unwrap().to_owned(),
                case["error"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let ruby_message = |name: &str| {
        errors[name]
            .split_once(": ")
            .map(|(_, message)| message.to_owned())
            .unwrap()
    };

    let both = declaration_with_predicate(RdfPredicateDeclaration {
        predicate: "related".into(),
        namespace: Some("skos".into()),
        namespace_uri: None,
        to: "related".into(),
        kind: None,
        lang_tagged: Some(true),
        uri_reference: Some(true),
    });
    assert_eq!(
        RdfMapping::from_declaration(&both).unwrap_err().to_string(),
        ruby_message("lang_tagged_and_uri_reference")
    );

    let missing_name = declaration_with_predicate(RdfPredicateDeclaration {
        predicate: String::new(),
        namespace: Some("skos".into()),
        namespace_uri: None,
        to: "name".into(),
        kind: None,
        lang_tagged: None,
        uri_reference: None,
    });
    assert_eq!(
        RdfMapping::from_declaration(&missing_name)
            .unwrap_err()
            .to_string(),
        ruby_message("predicate_missing_name")
    );

    let missing_namespace = declaration_with_predicate(RdfPredicateDeclaration {
        predicate: "name".into(),
        namespace: None,
        namespace_uri: None,
        to: "name".into(),
        kind: None,
        lang_tagged: None,
        uri_reference: None,
    });
    assert_eq!(
        RdfMapping::from_declaration(&missing_namespace)
            .unwrap_err()
            .to_string(),
        ruby_message("predicate_missing_namespace")
    );

    let missing_to = declaration_with_predicate(RdfPredicateDeclaration {
        predicate: "name".into(),
        namespace: Some("skos".into()),
        namespace_uri: None,
        to: String::new(),
        kind: None,
        lang_tagged: None,
        uri_reference: None,
    });
    assert_eq!(
        RdfMapping::from_declaration(&missing_to)
            .unwrap_err()
            .to_string(),
        ruby_message("predicate_missing_to")
    );

    let member_without_namespace = RdfMappingDeclaration {
        version: RDF_MAPPING_VERSION,
        namespaces: vec![skos_namespace()],
        subject: None,
        types: Vec::new(),
        predicates: Vec::new(),
        members: vec![RdfMemberDeclaration {
            attr: "items".into(),
            link: Some(RdfMemberLinkDeclaration::Spec(RdfMemberLinkSpec {
                predicate: Some("member".into()),
                ..Default::default()
            })),
        }],
        context: None,
    };
    assert_eq!(
        RdfMapping::from_declaration(&member_without_namespace)
            .unwrap_err()
            .to_string(),
        ruby_message("member_predicate_without_namespace")
    );

    let member_with_both = RdfMappingDeclaration {
        version: RDF_MAPPING_VERSION,
        namespaces: vec![skos_namespace()],
        subject: None,
        types: Vec::new(),
        predicates: Vec::new(),
        members: vec![RdfMemberDeclaration {
            attr: "items".into(),
            link: Some(RdfMemberLinkDeclaration::Spec(RdfMemberLinkSpec {
                predicate: Some("member".into()),
                host: Some("link".into()),
                ..Default::default()
            })),
        }],
        context: None,
    };
    assert_eq!(
        RdfMapping::from_declaration(&member_with_both)
            .unwrap_err()
            .to_string(),
        ruby_message("member_predicate_and_link")
    );

    // The remaining Ruby constructors (class-typed namespace checks and the
    // old key-value map_element refusal) have no wire declaration form; the
    // fixture records the Ruby messages and the wire validator refuses the
    // analogous malformed shapes (declared namespace prefixes, unknown keys).
    assert!(errors["map_element"].contains("RDF mappings use `predicate`"));
}

#[test]
fn explicit_context_merge_matches_ruby() {
    let fixture = fixture();
    let case = &fixture["context_merge_cases"];
    let base_declaration = |context: Option<RdfContextDeclaration>| RdfMappingDeclaration {
        version: RDF_MAPPING_VERSION,
        namespaces: vec![skos_namespace(), ex_namespace()],
        subject: Some(RdfSubjectDeclaration {
            template: Some("http://example.org/{name}".into()),
            host: None,
        }),
        types: vec!["skos:Concept".into()],
        predicates: vec![
            RdfPredicateDeclaration {
                predicate: "name".into(),
                namespace: Some("ex".into()),
                namespace_uri: None,
                to: "name".into(),
                kind: Some(RdfPredicateKind::Plain),
                lang_tagged: None,
                uri_reference: None,
            },
            RdfPredicateDeclaration {
                predicate: "description".into(),
                namespace: Some("ex".into()),
                namespace_uri: None,
                to: "description".into(),
                kind: Some(RdfPredicateKind::Plain),
                lang_tagged: None,
                uri_reference: None,
            },
        ],
        members: Vec::new(),
        context,
    };
    let derived = RdfModel::from_declaration(&base_declaration(None)).unwrap();
    assert_eq!(
        Value::Object(derived.mapping.jsonld_context().to_hash()),
        case["derived"],
        "derived context"
    );
    let explicit: RdfContextDeclaration = serde_json::from_value(case["explicit"].clone()).unwrap();
    let merged = RdfModel::from_declaration(&base_declaration(Some(explicit))).unwrap();
    assert_eq!(
        Value::Object(merged.mapping.jsonld_context().to_hash()),
        case["context"],
        "explicit context merge"
    );
    let document = rdf::model_to_data(&case["attrs"], &merged).unwrap();
    assert_eq!(document["@context"], case["context"]);
    // The explicit term keeps the derived predicate term's position while
    // replacing its definition with the complex term object.
    let merged_context = merged.mapping.jsonld_context().to_hash();
    let keys: Vec<&String> = merged_context.keys().collect();
    let position = |key: &str| keys.iter().position(|name| name.as_str() == key).unwrap();
    assert!(position("description") < position("date"));
    assert!(position("name") < position("description"));
}

#[test]
fn host_bindings_match_ruby_and_refuse_unbound() {
    let fixture = fixture();
    let cases = &fixture["host_cases"];

    // Ruby `subject { |m| "http://example.org/" + m.code.reverse }`.
    let mut subject_model = model(
        &["ex"],
        None,
        &["ex:Thing"],
        vec![PredicateRule::new("notation", EX, "code")],
        vec![],
    );
    subject_model.mapping.subject_host = Some("subject".into());
    let subject_bindings = RdfHostBindings::new().subject("subject", |instance| {
        let code: String = instance["code"].as_str().unwrap().chars().rev().collect();
        format!("http://example.org/{code}")
    });
    let subject_case = &cases["subject"];
    let attrs = subject_case["attrs"].clone();
    let data = rdf::model_to_data_with_bindings(&attrs, &subject_model, &subject_bindings)
        .expect("host subject binding");
    assert_eq!(data, subject_case["jsonld"]);
    assert_eq!(
        jsonld::to_jsonld_with_bindings(
            &attrs,
            &subject_model,
            &subject_bindings,
            &JsonGeneratorOptions::default()
        )
        .unwrap(),
        subject_case["jsonld_output"].as_str().unwrap()
    );
    let turtle =
        turtle::model_to_turtle_with_bindings(&attrs, &subject_model, &subject_bindings).unwrap();
    let parsed = turtle::parse_strict(&turtle).unwrap();
    assert!(graphs_equivalent(
        &triples_from_fixture(&subject_case["turtle_graph"]),
        &triples_from_graph(&parsed)
    ));

    let unbound = rdf::model_to_data(&attrs, &subject_model).unwrap_err();
    assert_eq!(unbound.refusal_clause(), Some("format.rdf.host-binding"));
    assert!(unbound
        .to_string()
        .contains("refused clause format.rdf.host-binding:"));
    assert_eq!(unbound.reason(), lutaml_rs::ErrorReason::UnsupportedMapping);
    let jsonld_error =
        jsonld::to_jsonld(&attrs, &subject_model, &JsonGeneratorOptions::default()).unwrap_err();
    assert_eq!(
        jsonld_error.refusal_clause(),
        Some("format.rdf.host-binding")
    );
    let turtle_error = turtle::model_to_turtle(&attrs, &subject_model).unwrap_err();
    assert_eq!(
        turtle_error.refusal_clause(),
        Some("format.rdf.host-binding")
    );

    // Ruby `members :children, link: ->(m) { "skos:#{m.kind}" }`.
    let child = model(
        &["skos", "ex"],
        Some("http://example.org/item/{cid}"),
        &["skos:Concept"],
        vec![PredicateRule::new("prefLabel", SKOS, "cid")],
        vec![],
    );
    let link_model = model(
        &["skos", "ex"],
        Some("http://example.org/group/{name}"),
        &["skos:Collection"],
        vec![PredicateRule::new("prefLabel", SKOS, "name")],
        vec![(MemberRule::new("children").with_link_host("link"), child)],
    )
    .collection("children");
    let link_bindings = RdfHostBindings::new().member_link("link", |member| {
        format!("skos:{}", member["kind"].as_str().unwrap())
    });
    let link_case = &cases["member_link"];
    let attrs = link_case["attrs"].clone();
    let data = rdf::model_to_data_with_bindings(&attrs, &link_model, &link_bindings).unwrap();
    assert_eq!(data, link_case["jsonld"]);
    assert_eq!(
        jsonld::to_jsonld_with_bindings(
            &attrs,
            &link_model,
            &link_bindings,
            &JsonGeneratorOptions::default()
        )
        .unwrap(),
        link_case["jsonld_output"].as_str().unwrap()
    );
    let turtle =
        turtle::model_to_turtle_with_bindings(&attrs, &link_model, &link_bindings).unwrap();
    let parsed = turtle::parse_strict(&turtle).unwrap();
    assert!(graphs_equivalent(
        &triples_from_fixture(&link_case["turtle_graph"]),
        &triples_from_graph(&parsed)
    ));
    // JSON-LD member references use the member key and child subjects; Ruby's
    // LinkedDataTransform never resolves the linking predicate for JSON-LD, so
    // an unbound link binding still renders the same graph.
    let unbound_jsonld =
        rdf::model_to_data(&attrs, &link_model).expect("JSON-LD never resolves member links");
    assert_eq!(unbound_jsonld, link_case["jsonld"]);
    // Turtle resolves the linking predicate through the host binding and
    // refuses when it is unbound.
    let unbound_turtle = turtle::model_to_turtle(&attrs, &link_model).unwrap_err();
    assert_eq!(
        unbound_turtle.refusal_clause(),
        Some("format.rdf.host-binding")
    );
}

#[test]
fn host_option_boundaries_match_ruby() {
    let fixture = fixture();
    let options = &fixture["host_option_cases"];
    let basic_model = transform_model("basic").unwrap();
    let basic_attrs = fixture_transform_attrs(&fixture, "basic");
    let jsonld_options = &options["jsonld"];

    assert_eq!(
        jsonld::to_jsonld(&basic_attrs, &basic_model, &JsonGeneratorOptions::default()).unwrap(),
        jsonld_options["default"].as_str().unwrap(),
        "compact default bytes"
    );
    assert_eq!(
        jsonld::to_jsonld(&basic_attrs, &basic_model, &JsonGeneratorOptions::pretty()).unwrap(),
        jsonld_options["pretty"].as_str().unwrap(),
        "pretty bytes"
    );
    let state = JsonGeneratorOptions {
        indent: Some("  ".into()),
        object_nl: Some("\n".into()),
        space: Some(" ".into()),
        ..Default::default()
    };
    assert_eq!(
        jsonld::to_jsonld(&basic_attrs, &basic_model, &state).unwrap(),
        jsonld_options["state"].as_str().unwrap(),
        "JSON::State bytes"
    );
    assert_eq!(
        jsonld::to_jsonld(&basic_attrs, &basic_model, &JsonGeneratorOptions::default()).unwrap(),
        jsonld_options["compact_state"].as_str().unwrap(),
        "default JSON::State bytes"
    );
    let members_model = transform_model("members").unwrap();
    let members_attrs = fixture_transform_attrs(&fixture, "members");
    assert_eq!(
        jsonld::to_jsonld(
            &members_attrs,
            &members_model,
            &JsonGeneratorOptions::pretty()
        )
        .unwrap(),
        jsonld_options["members_pretty"].as_str().unwrap(),
        "members pretty bytes"
    );
    assert_eq!(
        jsonld::to_jsonld(&members_attrs, &members_model, &state).unwrap(),
        jsonld_options["members_state"].as_str().unwrap(),
        "members JSON::State bytes"
    );

    // YAML-LD Psych representation options are a named host boundary.
    let yamlld_options = &options["yamlld"];
    let default_yaml = lutaml_rs::yamlld::to_yamlld(&basic_attrs, &basic_model).unwrap();
    #[cfg(feature = "yaml")]
    assert_eq!(
        default_yaml,
        yamlld_options["default"].as_str().unwrap(),
        "default Psych YAML-LD bytes"
    );
    assert_eq!(
        lutaml_rs::yamlld::parse(&default_yaml).unwrap(),
        jsonld::parse(jsonld_options["default"].as_str().unwrap()).unwrap()
    );
    assert_ne!(
        yamlld_options["default"], yamlld_options["indentation4"],
        "Ruby Psych indentation option changes its bytes"
    );
    let indent4 = lutaml_rs::yamlld::YamlLdOptions {
        indentation: 4,
        ..Default::default()
    };
    assert_eq!(
        lutaml_rs::yamlld::to_yamlld_with_options(
            &basic_attrs,
            &basic_model,
            &lutaml_rs::yamlld::YamlLdOptions::default()
        )
        .unwrap(),
        default_yaml
    );
    let adapter =
        lutaml_rs::yamlld::Adapter::new(rdf::model_to_data(&basic_attrs, &basic_model).unwrap());
    assert_eq!(adapter.to_yamlld().unwrap(), default_yaml);
    #[cfg(feature = "yaml")]
    {
        assert_eq!(
            lutaml_rs::yamlld::to_yamlld_with_options(&basic_attrs, &basic_model, &indent4)
                .unwrap(),
            yamlld_options["indentation4"].as_str().unwrap(),
            "indentation4 through yeptris EmitOptions"
        );
        assert_eq!(
            adapter.to_yamlld_with_options(&indent4).unwrap(),
            yamlld_options["indentation4"].as_str().unwrap()
        );
        let header = lutaml_rs::yamlld::YamlLdOptions {
            header: true,
            ..Default::default()
        };
        let header_output =
            lutaml_rs::yamlld::to_yamlld_with_options(&basic_attrs, &basic_model, &header).unwrap();
        assert_eq!(header_output, yamlld_options["header"].as_str().unwrap());
        assert_eq!(header_output, format!("%YAML 1.1\n{default_yaml}"));
        let canonical = lutaml_rs::yamlld::YamlLdOptions {
            canonical: true,
            ..Default::default()
        };
        assert_eq!(
            lutaml_rs::yamlld::to_yamlld_with_options(&basic_attrs, &basic_model, &canonical)
                .unwrap(),
            yamlld_options["canonical"].as_str().unwrap(),
            "Psych/libyaml canonical YAML-LD bytes"
        );
        let canonical_header = lutaml_rs::yamlld::YamlLdOptions {
            canonical: true,
            header: true,
            ..Default::default()
        };
        assert_eq!(
            lutaml_rs::yamlld::to_yamlld_with_options(
                &basic_attrs,
                &basic_model,
                &canonical_header
            )
            .unwrap(),
            yamlld_options["canonical_header"].as_str().unwrap(),
            "canonical header YAML-LD bytes"
        );
        let line_width20 = lutaml_rs::yamlld::YamlLdOptions {
            line_width: Some(20),
            ..Default::default()
        };
        let folded =
            lutaml_rs::yamlld::to_yamlld_with_options(&basic_attrs, &basic_model, &line_width20)
                .unwrap();
        assert_eq!(
            folded,
            yamlld_options["line_width20"].as_str().unwrap(),
            "folded-block YAML-LD bytes"
        );
        assert!(folded.contains(">-"), "{folded}");
    }
    #[cfg(not(feature = "yaml"))]
    {
        for options in [
            lutaml_rs::yamlld::YamlLdOptions {
                indentation: 4,
                ..Default::default()
            },
            lutaml_rs::yamlld::YamlLdOptions {
                canonical: true,
                ..Default::default()
            },
            lutaml_rs::yamlld::YamlLdOptions {
                line_width: Some(20),
                ..Default::default()
            },
        ] {
            let error =
                lutaml_rs::yamlld::to_yamlld_with_options(&basic_attrs, &basic_model, &options)
                    .unwrap_err();
            assert_eq!(
                error.refusal_clause(),
                Some("format.yamlld.representation-options")
            );
            assert!(error.to_string().contains("`yaml` feature"));
        }
        assert_eq!(
            adapter
                .to_yamlld_with_options(&indent4)
                .unwrap_err()
                .refusal_clause(),
            Some("format.yamlld.representation-options")
        );
    }

    // Ruby's Turtle adapter accepts and ignores parse/write options.
    let adapter_case = &options["turtle_adapter"];
    let sample = fixture["turtle_parse_cases"]["valid"]["input"]
        .as_str()
        .unwrap();
    let graph = turtle::Adapter::parse(sample);
    assert_eq!(
        graph.len() as u64,
        adapter_case["parse_default_count"].as_u64().unwrap()
    );
    assert_eq!(
        graph.len() as u64,
        adapter_case["parse_options_count"].as_u64().unwrap()
    );
    assert_eq!(
        adapter_case["write_default"], adapter_case["write_options"],
        "Ruby ignores Turtle adapter options"
    );
    assert_eq!(
        turtle::Adapter::to_turtle(&graph),
        turtle::to_turtle(&turtle::parse_strict(sample).unwrap())
    );

    // YAML-LD safe loading: disallowed Ruby object tags and malformed YAML
    // refuse (Ruby: Psych::DisallowedClass / Psych::SyntaxError).
    for (name, case) in options["yamlld_parse_cases"].as_object().unwrap() {
        let input = case["input"].as_str().unwrap();
        assert!(
            lutaml_rs::yamlld::parse(input).is_err(),
            "YAML-LD {name} must refuse"
        );
        let ruby_error = case["error"].as_str().unwrap();
        assert!(
            ruby_error.starts_with("Psych::"),
            "{name}: unexpected Ruby error {ruby_error}"
        );
    }
    for (name, case) in options["jsonld_parse_cases"].as_object().unwrap() {
        let input = case["input"].as_str().unwrap();
        assert!(jsonld::parse(input).is_err(), "JSON-LD {name} must refuse");
        assert!(case["error"]
            .as_str()
            .unwrap()
            .starts_with("JSON::ParserError"));
    }
}

#[test]
fn turtle_writer_bytes_match_ruby_for_fixture_models() {
    let fixture = fixture();
    let mut checked = 0;
    for case in fixture["transforms"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let Some(ruby_output) = case.get("turtle_output").and_then(Value::as_str) else {
            continue;
        };
        let model = transform_model(name).unwrap_or_else(|| panic!("missing transform {name}"));
        let output = turtle::model_to_turtle(&case["attrs"], &model)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(output, ruby_output, "{name}: Ruby RDF::Turtle byte parity");
        let expected = triples_from_fixture(&case["turtle_graph"]);
        assert!(
            graphs_equivalent(
                &expected,
                &triples_from_graph(&turtle::parse_strict(&output).unwrap())
            ),
            "{name}: emitted Turtle graph differs"
        );
        checked += 1;
    }
    assert!(
        checked >= 20,
        "expected the fixture Turtle outputs, got {checked}"
    );
}
