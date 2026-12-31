//! Declarative mutable defaults (#143): each instance owns an independent copy
//! of neutral hash and collection defaults (Ruby spec/lutaml/model/
//! mutable_default_spec.rb); executable Proc defaults remain refused by clause.
#![cfg(feature = "generator")]

#[allow(dead_code)]
mod support;

use serde_json::json;

fn bundle() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "lml_bundle": 1,
        "roots": ["MutableDoc@default"],
        "capabilities": ["json"],
        "value_types": {},
        "models": {
            "MutableDoc@default": {
                "lml": 2,
                "model": "MutableDoc",
                "register": "default",
                "attributes": [
                    {
                        "name": "prefs",
                        "type": {"kind": "builtin", "name": "hash"},
                        "default": {"present": true, "value": {
                            "theme": "dark",
                            "nested": {"a": "1"}
                        }}
                    },
                    {
                        "name": "tags",
                        "type": {"kind": "builtin", "name": "string"},
                        "collection": {"min": 0, "max": null},
                        "default": {"present": true, "value": ["x"]}
                    }
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["prefs"], "to": "prefs"},
                    {"key": ["tags"], "to": "tags"}
                ]}}
            }
        }
    }))
    .unwrap()
}

#[test]
fn mutable_hash_and_collection_defaults_are_owned_independently_per_instance() {
    support::run_consumer(
        "defaults-mutable-consumer",
        &bundle(),
        &[],
        r##"
#[test]
fn defaults_are_independent_per_instance() {
    use json_codecs::*;
    use models::*;
    let mut first = read_MutableDoc_json_ruby("{}").unwrap();
    let second = read_MutableDoc_json_ruby("{}").unwrap();
    let Presence::Value(default_hash) = &second.prefs else { panic!("default hash") };
    assert_eq!(
        default_hash,
        &NeutralHash::from_pairs(vec![
            ("nested".into(), Neutral::Object(NeutralHash::from_pairs(vec![
                ("a".into(), Neutral::String("1".into()))
            ]))),
            ("theme".into(), Neutral::String("dark".into())),
        ])
    );
    assert!(matches!(&second.tags, Presence::Value(tags) if tags == &vec!["x".to_string()]));

    // Mutating one instance's collection does not leak to another instance.
    if let Presence::Value(tags) = &mut first.tags {
        tags.push("y".into());
    }
    assert!(matches!(&first.tags, Presence::Value(tags) if tags == &vec!["x".to_string(), "y".to_string()]));
    assert!(matches!(&second.tags, Presence::Value(tags) if tags == &vec!["x".to_string()]));

    // Replacing one instance's hash leaves the other instance's default intact.
    first.prefs = Presence::Value(NeutralHash::from_pairs(vec![(
        "theme".into(),
        Neutral::String("light".into()),
    )]));
    assert!(matches!(
        &second.prefs,
        Presence::Value(hash) if hash.get("theme") == Some(&Neutral::String("dark".into()))
    ));
    assert!(matches!(
        &first.prefs,
        Presence::Value(hash) if hash.get("theme") == Some(&Neutral::String("light".into()))
    ));
}
"##,
        "",
        &Default::default(),
    );
}
