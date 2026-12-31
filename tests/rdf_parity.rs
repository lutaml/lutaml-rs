//! Ruby-generated RDF/JSON-LD/YAML-LD/Turtle oracle
//! (`tests/fixtures/rdf_parity/generate.rb`).

use lutaml_rs::json_options::JsonGeneratorOptions;
use lutaml_rs::jsonld;
use lutaml_rs::rdf::{
    self, MemberRule, Namespace, NamespaceSet, PredicateRule, RdfMapping, RdfModel, XSD_BOOLEAN,
    XSD_INTEGER,
};
use lutaml_rs::turtle::{self, Graph, Term};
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
        "basic" | "basic_nil" => model(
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
        "collection" => model(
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
            Term::Literal {
                value: value.clone(),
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
