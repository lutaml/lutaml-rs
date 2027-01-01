//! Render policy matrix (#143): absent/nil/empty/default combinations across
//! generated key-value codecs and plan lowering, matched to Ruby's
//! `render_nil_spec.rb`, `render_empty_spec.rb` and
//! `tests/fixtures/xml_kv_parity` fixtures (`ParityKvRender`).
#![cfg(feature = "generator")]

#[allow(dead_code)]
mod support;

use lutaml_rs::contracts::{ErrorReason, TypeBindings};
use lutaml_rs::plan::PlanFormat;
use lutaml_rs::portable::PortableDeclaration;
use serde_json::{json, Value};

fn attribute(name: &str, extra: Value) -> Value {
    let mut attribute = json!({
        "name": name,
        "type": {"kind": "builtin", "name": "string"},
        "required": false,
        "collection": false,
        "default": {"present": false},
        "initialize_empty": false
    });
    if let Some(entries) = extra.as_object() {
        for (key, value) in entries {
            attribute[key] = value.clone();
        }
    }
    attribute
}

fn render_rule(key: &str, render: Value) -> Value {
    json!({"key": [key], "to": key, "render": render})
}

fn render_bundle(format: &str) -> Value {
    let collection = json!({"min": 0, "max": null});
    let attributes = json!([
        attribute("as_nil", json!({})),
        attribute("as_empty", json!({})),
        attribute("as_empty_list", json!({"collection": collection})),
        attribute("omitted", json!({})),
        attribute("empty_keep", json!({"collection": collection})),
        attribute("empty_true", json!({})),
        attribute("empty_nil", json!({})),
        attribute("empty_omit", json!({})),
        attribute("full", json!({})),
        attribute(
            "default_off",
            json!({"default": {"present": true, "value": "d"}})
        ),
        attribute(
            "default_on",
            json!({"default": {"present": true, "value": "d"}})
        )
    ]);
    let rules = json!([
        render_rule("as_nil", json!({"nil": "as_nil"})),
        render_rule("as_empty", json!({"nil": "as_empty"})),
        render_rule("as_empty_list", json!({"nil": "as_empty"})),
        render_rule("omitted", json!({"nil": "omit"})),
        render_rule("empty_keep", json!({"empty": "as_empty"})),
        render_rule("empty_true", json!({"empty": true})),
        render_rule("empty_nil", json!({"empty": "as_nil"})),
        render_rule("empty_omit", json!({"empty": "omit"})),
        render_rule("full", json!({})),
        render_rule("default_off", json!({"default": false})),
        render_rule("default_on", json!({"default": true}))
    ]);
    let mapping = json!({"rules": rules});
    let mut mappings = serde_json::Map::new();
    mappings.insert(format.into(), mapping);
    json!({
        "lml_bundle": 1,
        "roots": ["Render::Matrix@default"],
        "capabilities": [format],
        "value_types": {},
        "models": {
            "Render::Matrix@default": {
                "lml": 2,
                "model": "Render::Matrix",
                "register": "default",
                "attributes": attributes,
                "mappings": mappings
            }
        }
    })
}

#[test]
fn generated_key_value_codecs_apply_the_ruby_render_policy_matrix() {
    let bundle = render_bundle("json");
    support::run_consumer(
        "render-policy-matrix-consumer",
        &serde_json::to_vec(&bundle).unwrap(),
        &[],
        r##"
#[test]
fn nil_empty_and_default_policies_match_ruby() {
    use json_codecs::*;
    let input = r#"{"as_nil":null,"as_empty":null,"as_empty_list":null,"omitted":null,"empty_keep":[],"empty_true":"","empty_nil":"","empty_omit":"","full":"v"}"#;
    let model = read_Render_Matrix_json(input).unwrap();
    let output = write_Render_Matrix_json(&model).unwrap();
    let output: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        output,
        serde_json::json!({
            "as_nil": null,
            "as_empty": "",
            "as_empty_list": [],
            "empty_keep": [],
            "empty_true": "",
            "empty_nil": null,
            "full": "v"
        }),
        "ruby ParityKvRender + render_nil/render_empty matrix"
    );
    // The Hash codec applies the same policy over its map boundary.
    let hash_input: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(input).unwrap();
    let model = read_Render_Matrix_hash(&hash_input).unwrap();
    let hash = write_Render_Matrix_hash(&model).unwrap();
    // Hash uses the Ruby profile: defaults apply on read, and render_nil
    // policies also render unattended nil fields (Ruby attributes default to nil).
    assert_eq!(
        serde_json::Value::Object(hash),
        serde_json::json!({
            "as_nil": null,
            "as_empty": "",
            "as_empty_list": [],
            "empty_keep": [],
            "empty_true": "",
            "empty_nil": null,
            "full": "v",
            "default_on": "d"
        })
    );

    // Present non-empty values are never rewritten by any empty/nil policy.
    let full = r#"{"as_nil":"n","as_empty":"e","as_empty_list":["x"],"omitted":"o","empty_keep":["y"],"empty_true":"t","empty_nil":"u","empty_omit":"z","full":"v"}"#;
    let model = read_Render_Matrix_json(full).unwrap();
    let output: serde_json::Value =
        serde_json::from_str(&write_Render_Matrix_json(&model).unwrap()).unwrap();
    assert_eq!(output, serde_json::from_str::<serde_json::Value>(full).unwrap());

    // Decoding keeps explicit nil distinct from absent for the nil policies.
    let model = read_Render_Matrix_json(r#"{"as_nil":null,"as_empty":null}"#).unwrap();
    assert!(matches!(model.as_nil, models::Presence::Null));
    assert!(matches!(model.as_empty, models::Presence::Null));
    assert!(matches!(model.omitted, models::Presence::Absent));
}

#[test]
fn render_default_uses_applied_default_provenance() {
    use json_codecs::*;
    // Ruby using_default?: defaults applied on read are suppressed unless
    // render_default is true; caller-provided values are always rendered.
    let model = read_Render_Matrix_json_ruby("{}").unwrap();
    let output: serde_json::Value = serde_json::from_str(
        &write_Render_Matrix_json_ruby(&model).unwrap(),
    )
    .unwrap();
    // Ruby attributes default to nil; render_nil policies still render the
    // unattended nil values (as_nil -> null, as_empty -> "" / []).
    assert_eq!(
        output,
        serde_json::json!({
            "as_nil": null,
            "as_empty": "",
            "as_empty_list": [],
            "default_on": "d"
        })
    );
    let model = read_Render_Matrix_json_ruby(r#"{"default_off":"explicit"}"#).unwrap();
    let output: serde_json::Value = serde_json::from_str(
        &write_Render_Matrix_json_ruby(&model).unwrap(),
    )
    .unwrap();
    assert_eq!(
        output,
        serde_json::json!({
            "as_nil": null,
            "as_empty": "",
            "as_empty_list": [],
            "default_off": "explicit",
            "default_on": "d"
        })
    );
    let model = read_Render_Matrix_json_ruby(r#"{"default_off":"d","default_on":"x"}"#).unwrap();
    let output: serde_json::Value = serde_json::from_str(
        &write_Render_Matrix_json_ruby(&model).unwrap(),
    )
    .unwrap();
    assert_eq!(
        output,
        serde_json::json!({
            "as_nil": null,
            "as_empty": "",
            "as_empty_list": [],
            "default_off": "d",
            "default_on": "x"
        })
    );
}
"##,
        "",
        &TypeBindings::new(),
    );
}

#[test]
fn key_value_render_policy_refusals_match_ruby_mapping_validators() {
    let bindings = TypeBindings::new();

    // Ruby KeyValue::Mapping#validate! refuses :as_blank.
    let mut blank = render_bundle("json");
    blank["models"]["Render::Matrix@default"]["mappings"]["json"]["rules"][1]["render"] =
        json!({"nil": "as_blank"});
    let declaration = PortableDeclaration::load_json(&blank.to_string()).unwrap();
    let error = declaration.plan_graph(PlanFormat::Json).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error.detail.as_deref().unwrap().contains("as_blank"));
    let error = declaration.generate_json_codecs(&bindings).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error.detail.as_deref().unwrap().contains("as_blank"));

    // Unknown policy names are refused rather than silently ignored.
    let mut unknown = render_bundle("json");
    unknown["models"]["Render::Matrix@default"]["mappings"]["json"]["rules"][1]["render"] =
        json!({"nil": "execute"});
    let declaration = PortableDeclaration::load_json(&unknown.to_string()).unwrap();
    assert_eq!(
        declaration.plan_graph(PlanFormat::Json).unwrap_err().reason,
        ErrorReason::UnsupportedMapping
    );

    // Ruby TOML mapping validation refuses nil-valued render policies.
    for (key, render) in [
        ("nil", json!({"nil": "as_nil"})),
        ("nil-true", json!({"nil": true})),
        ("empty", json!({"empty": "as_nil"})),
    ] {
        let mut toml = render_bundle("toml");
        toml["models"]["Render::Matrix@default"]["mappings"]["toml"]["rules"][1]["render"] = render;
        let declaration = PortableDeclaration::load_json(&toml.to_string()).unwrap();
        let error = declaration.plan_graph(PlanFormat::Toml).unwrap_err();
        assert_eq!(error.reason, ErrorReason::UnsupportedMapping, "{key}");
        assert!(
            error
                .detail
                .as_deref()
                .unwrap()
                .contains("nil values are not supported in toml format"),
            "{key}: {error:?}"
        );
    }
    // render_empty: as_empty and render_nil: as_empty are valid for TOML;
    // only policies that emit nil are refused.
    let mut toml = render_bundle("toml");
    let rules = &mut toml["models"]["Render::Matrix@default"]["mappings"]["toml"]["rules"];
    rules[0]["render"] = json!({"nil": "as_empty"});
    rules[4]["render"] = json!({"empty": "as_empty"});
    rules[6]["render"] = json!({"empty": "as_empty"});
    let declaration = PortableDeclaration::load_json(&toml.to_string()).unwrap();
    declaration.plan_graph(PlanFormat::Toml).unwrap();

    #[cfg(feature = "toml")]
    {
        let mut toml = render_bundle("toml");
        toml["models"]["Render::Matrix@default"]["mappings"]["toml"]["rules"][1]["render"] =
            json!({"nil": "as_nil"});
        let declaration = PortableDeclaration::load_json(&toml.to_string()).unwrap();
        let error = declaration.generate_toml_codecs(&bindings).unwrap_err();
        assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
        assert!(error
            .detail
            .as_deref()
            .unwrap()
            .contains("nil values are not supported in toml format"));
    }
}

/// Ruby's XML mapping validator refuses `render_nil: :as_empty` while
/// accepting `render_empty: :as_empty` (the empty slot's natural policy,
/// written as an empty element). The LML v2 `render` names travel unchanged,
/// so the XML plan and generated codec both refuse the nil slot with the
/// Ruby message.
#[cfg(feature = "xml")]
#[test]
fn xml_render_policy_refuses_as_empty_for_nil_like_ruby() {
    let bindings = TypeBindings::new();
    let xml_bundle = |render: Value| {
        json!({
            "lml_bundle": 1,
            "roots": ["Render::Xml@default"],
            "capabilities": ["xml"],
            "value_types": {},
            "models": {
                "Render::Xml@default": {
                    "lml": 2,
                    "model": "Render::Xml",
                    "register": "default",
                    "attributes": [attribute("a", json!({}))],
                    "mappings": {
                        "xml": {
                            "root": {"element": "render"},
                            "namespace": {"mode": "inherit"},
                            "rules": [{
                                "kind": "element",
                                "name": ["a"],
                                "to": "a",
                                "render": render,
                                "namespace": {"mode": "inherit"}
                            }]
                        }
                    }
                }
            }
        })
    };
    let refused = xml_bundle(json!({"nil": "as_empty"}));
    let declaration = PortableDeclaration::load_json(&refused.to_string()).unwrap();
    let error = declaration.plan_graph(PlanFormat::Xml).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(
        error
            .detail
            .as_deref()
            .unwrap()
            .contains(":as_empty is not supported for XML mappings"),
        "{error:?}"
    );
    let error = declaration.generate_xml_codecs(&bindings).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(
        error
            .detail
            .as_deref()
            .unwrap()
            .contains(":as_empty is not supported for XML mappings"),
        "{error:?}"
    );

    // The empty slot's as_empty and the blank policy are valid XML policies.
    for render in [json!({"empty": "as_empty"}), json!({"nil": "as_blank"})] {
        let accepted = xml_bundle(render);
        let declaration = PortableDeclaration::load_json(&accepted.to_string()).unwrap();
        declaration.plan_graph(PlanFormat::Xml).unwrap();
        declaration.generate_xml_codecs(&bindings).unwrap();
    }
}
