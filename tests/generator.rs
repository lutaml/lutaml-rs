mod contracts {
    pub use lutaml_rs::contracts::*;
}
mod values {
    pub use lutaml_rs::values::*;
}
#[path = "../src/generator/mod.rs"]
mod generator;
use contracts::*;
use generator::RustEmitter;
use std::collections::BTreeMap;
fn attribute(name: &str, ty: TypeRef) -> Attribute {
    Attribute {
        name: name.into(),
        value_type: ty,
        required: false,
        collection: Collection::Scalar(ScalarCollection),
        default: DefaultValue::Absent,
        initialize_empty: false,
        discriminator: None,
        scalar_members: None,
        reference: None,
        enumeration: None,
        facets: None,
    }
}
fn string(name: &str) -> Attribute {
    attribute(
        name,
        TypeRef::Builtin {
            name: BuiltinType::String,
        },
    )
}
fn model(name: &str, attributes: Vec<Attribute>) -> ModelDocument {
    ModelDocument {
        lml: 2,
        model: name.into(),
        register: "default".into(),
        attributes,
        mappings: Mappings::default(),
        ordered_content: None,
        choices: None,
        custom_initialize: false,
        evolution: None,
    }
}
/// A `custom_initialize` model: declared data plus a handwritten-initializer stub.
fn money() -> ModelDocument {
    let mut currency = string("currency");
    currency.required = true;
    let mut money = model("Money", vec![currency, string("note")]);
    money.custom_initialize = true;
    money
}
fn bundle() -> Bundle {
    let mut title = string("title");
    title.required = true;
    let mut enabled = attribute(
        "enabled",
        TypeRef::Builtin {
            name: BuiltinType::Boolean,
        },
    );
    enabled.default = DefaultValue::Present(NeutralValue::Boolean(false));
    enabled.enumeration = Some(vec![
        NeutralValue::Boolean(false),
        NeutralValue::Boolean(true),
    ]);
    let mut tags = string("tags");
    tags.collection = Collection::Bounded {
        min: 1,
        max: Some(2),
        class_binding: None,
        sort: None,
    };
    let child = attribute(
        "child",
        TypeRef::Model {
            id: "Node@default".into(),
        },
    );
    let amount = attribute(
        "amount",
        TypeRef::Builtin {
            name: BuiltinType::Decimal,
        },
    );
    let mut item = attribute(
        "item",
        TypeRef::Model {
            id: "Leaf@default".into(),
        },
    );
    item.discriminator = Some(Discriminator {
        attribute: "kind".into(),
        cases: BTreeMap::from([
            ("leaf".into(), "Leaf@default".into()),
            ("node".into(), "Node@default".into()),
        ]),
        strict: false,
    });
    let mut node = model("Node", vec![title, enabled, tags, child, amount, item]);
    node.ordered_content = Some(OrderedContent {
        member: "__lml_content".into(),
        version: 1,
    });
    Bundle {
        lml_bundle: 1,
        roots: vec!["Node@default".into()],
        models: BTreeMap::from([
            ("Node@default".into(), node),
            ("Money@default".into(), money()),
            (
                "Leaf@default".into(),
                model("Leaf", vec![string("text"), string("kind")]),
            ),
        ]),
        value_types: BTreeMap::new(),
        capabilities: vec![],
        provenance: None,
    }
}
fn parg() -> Vec<PargClassBinding> {
    vec![PargClassBinding {
        rule: "leaf".into(),
        model_id: "Leaf@default".into(),
        captures: BTreeMap::from([("body".into(), "text".into())]),
    }]
}
#[test]
fn xml_models_keep_serde_optional_for_scalar_models() {
    let b = Bundle {
        lml_bundle: 1,
        roots: vec!["Leaf@default".into()],
        models: BTreeMap::from([("Leaf@default".into(), model("Leaf", vec![string("text")]))]),
        value_types: BTreeMap::new(),
        capabilities: vec![],
        provenance: None,
    };
    let generated = RustEmitter
        .generate_xml_models(&b, &TypeBindings::new())
        .unwrap();
    let source = &generated["models.rs"];
    assert!(source.contains("cfg_attr(feature = \"model-serde\", derive(Serialize, Deserialize))"));
    assert!(source.contains("fn validate_phase(&self, _choices:bool)"));
}

#[test]
fn xml_models_keep_default_provenance_serde_optional() {
    let mut text = string("text");
    text.default = DefaultValue::Present(NeutralValue::String("default".into()));
    let b = Bundle {
        lml_bundle: 1,
        roots: vec!["Leaf@default".into()],
        models: BTreeMap::from([("Leaf@default".into(), model("Leaf", vec![text]))]),
        value_types: BTreeMap::new(),
        capabilities: vec![],
        provenance: None,
    };
    let generated = RustEmitter
        .generate_xml_models(&b, &TypeBindings::new())
        .unwrap();
    assert!(generated["models.rs"].contains(
        "#[cfg_attr(feature = \"model-serde\", serde(rename = \"__lml_applied\", skip_deserializing, skip_serializing_if = \"AppliedDefaults::hidden\"))]"
    ));
    let ordinary = RustEmitter
        .generate_models(&b, &TypeBindings::new())
        .unwrap();
    assert!(ordinary["models.rs"].contains(
        "#[serde(rename = \"__lml_applied\", skip_deserializing, skip_serializing_if = \"AppliedDefaults::hidden\")]"
    ));
}

#[test]
fn static_sources_are_deterministic_and_match_compiled_fixture() {
    let b = bundle();
    let sources = RustEmitter
        .generate_models(&b, &TypeBindings::new())
        .unwrap();
    assert_eq!(
        sources,
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap()
    );
    let binders = RustEmitter.generate_parg_bindings(&b, &parg()).unwrap();
    if std::env::var_os("LUTAML_UPDATE_FIXTURES").is_some() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/rust_generated/src");
        std::fs::write(dir.join("models.rs"), &sources["models.rs"]).unwrap();
        std::fs::write(dir.join("parg_bindings.rs"), &binders["parg_bindings.rs"]).unwrap();
    }

    assert_eq!(
        sources["models.rs"],
        include_str!("fixtures/rust_generated/src/models.rs")
    );
    assert_eq!(
        binders["parg_bindings.rs"],
        include_str!("fixtures/rust_generated/src/parg_bindings.rs")
    );
}
#[test]
fn collisions_and_unknown_targets_are_explicit() {
    let mut b = bundle();
    b.models
        .insert("Other@default".into(), model("Node", vec![]));
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::ReservedMember
    );
    let mut b = bundle();
    b.models.get_mut("Leaf@default").unwrap().attributes = vec![string("a-b"), string("a_b")];
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::ReservedMember
    );
    let mut b = bundle();
    b.models.remove("Leaf@default");
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::DanglingReference
    );
}
#[test]
fn pinned_sample_model_hash_default_generates() {
    let mut b: Bundle =
        serde_json::from_str(include_str!("fixtures/lutaml_corpus/parity/schema.json")).unwrap();
    b.roots = vec!["SampleModel@default".into()];
    b.models.retain(|id, _| {
        matches!(
            id.as_str(),
            "SampleModel@default" | "SampleModelTag@default"
        )
    });
    RustEmitter
        .generate_models(&b, &TypeBindings::new())
        .unwrap();
}

#[test]
fn hash_defaults_accept_neutral_objects_and_reject_scalar_shapes() {
    let mut b = bundle();
    let a = &mut b.models.get_mut("Leaf@default").unwrap().attributes[0];
    a.value_type = TypeRef::Builtin {
        name: BuiltinType::Hash,
    };
    for value in [
        serde_json::json!({}),
        serde_json::json!({"nested": {"items": [null, false, "text", -12, 42]}}),
        serde_json::json!({"limits": [-9_007_199_254_740_991_i64, 9_007_199_254_740_991_u64]}),
    ] {
        b.models.get_mut("Leaf@default").unwrap().attributes[0].default =
            DefaultValue::Present(serde_json::from_value(value).unwrap());
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap();
    }
    for value in [
        serde_json::json!(false),
        serde_json::json!(42),
        serde_json::json!("{}"),
        serde_json::json!([]),
        serde_json::json!({"nested": [9_007_199_254_740_992_u64]}),
        serde_json::json!({"nested": {"invalid": -9_007_199_254_740_992_i64}}),
    ] {
        b.models.get_mut("Leaf@default").unwrap().attributes[0].default =
            DefaultValue::Present(serde_json::from_value(value).unwrap());
        let err = RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err();
        assert_eq!(err.reason, ErrorReason::NonSerializableDefault);
        assert_eq!(err.location, "/models/Leaf@default/attributes/text");
    }
}

#[test]
fn invalid_defaults_bounds_and_unsupported_types_refuse() {
    let mut b = bundle();
    b.models.get_mut("Leaf@default").unwrap().attributes[0].default =
        DefaultValue::Present(NeutralValue::Boolean(false));
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::NonSerializableDefault
    );
    let mut b = bundle();
    b.models.get_mut("Leaf@default").unwrap().attributes[0].collection = Collection::Bounded {
        min: 2,
        max: Some(1),
        class_binding: None,
        sort: None,
    };
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::InvalidDocument
    );
    let mut b = bundle();
    {
        let a = &mut b.models.get_mut("Leaf@default").unwrap().attributes[0];
        a.value_type = TypeRef::Builtin {
            name: BuiltinType::Float,
        };
        a.default = DefaultValue::Present(NeutralValue::String("1.0e-05".into()));
    }
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::NonSerializableDefault
    );
    b.models.get_mut("Leaf@default").unwrap().attributes[0].default =
        DefaultValue::Present(NeutralValue::String("1.0e-5".into()));
    let models = RustEmitter
        .generate_models(&b, &TypeBindings::new())
        .unwrap();
    assert!(models["models.rs"].contains("PortableFloat>"));
    let mut b = bundle();
    b.models.get_mut("Leaf@default").unwrap().attributes[0].value_type = TypeRef::Builtin {
        name: BuiltinType::Date,
    };
    let models = RustEmitter
        .generate_models(&b, &TypeBindings::new())
        .unwrap();
    assert!(models["models.rs"].contains("Presence<LutamlDate>"));
}
#[test]
fn named_types_need_bindings_and_parg_is_statically_checked() {
    let mut b = bundle();
    b.value_types.insert(
        "Custom".into(),
        ValueType {
            base: BuiltinType::String,
            facets: BTreeMap::new(),
        },
    );
    b.models.get_mut("Leaf@default").unwrap().attributes[0].value_type = TypeRef::Value {
        id: "Custom".into(),
    };
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::MissingTypeBinding
    );
    let bindings = BTreeMap::from([(
        "Custom".into(),
        TypeBinding {
            rust_type: "crate::Custom".into(),
            codec: None,
        },
    )]);
    assert!(
        RustEmitter.generate_models(&b, &bindings).unwrap()["models.rs"]
            .contains("Presence<crate::Custom>")
    );
    let mut bindings = parg();
    bindings[0].captures.insert("bad".into(), "missing".into());
    assert_eq!(
        RustEmitter
            .generate_parg_bindings(&bundle(), &bindings)
            .unwrap_err()
            .reason,
        ErrorReason::InvalidDocument
    );
    let duplicate = vec![parg()[0].clone(), parg()[0].clone()];
    assert_eq!(
        RustEmitter
            .generate_parg_bindings(&bundle(), &duplicate)
            .unwrap_err()
            .reason,
        ErrorReason::ReservedMember
    );
}

#[test]
fn runtime_names_and_invalid_enum_literals_reject() {
    for name in ["String", "bool", "Presence"] {
        let mut b = bundle();
        b.models.get_mut("Leaf@default").unwrap().model = name.into();
        assert_eq!(
            RustEmitter
                .generate_models(&b, &TypeBindings::new())
                .unwrap_err()
                .reason,
            ErrorReason::ReservedMember
        );
    }
    let mut b = bundle();
    b.models.get_mut("Leaf@default").unwrap().attributes[0].enumeration =
        Some(vec![NeutralValue::Boolean(false)]);
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::NonSerializableDefault
    );
    let mut b = bundle();
    b.models.get_mut("Leaf@default").unwrap().attributes[0].enumeration = Some(vec![
        NeutralValue::String("same".into()),
        NeutralValue::String("same".into()),
    ]);
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::InvalidDocument
    );
}
#[test]
fn fields_keep_wire_identity_and_initialization_is_explicit() {
    let mut b = bundle();
    let mut empty = string("type");
    empty.collection = Collection::Bounded {
        min: 0,
        max: None,
        class_binding: None,
        sort: None,
    };
    empty.initialize_empty = true;
    b.models.get_mut("Leaf@default").unwrap().attributes =
        vec![empty, string("dash-name"), string("_")];
    let source = RustEmitter
        .generate_models(&b, &TypeBindings::new())
        .unwrap();
    assert!(source["models.rs"].contains("rename = \"type\""));
    assert!(source["models.rs"].contains("pub type_: Presence<Vec<String>>"));
    assert!(source["models.rs"].contains("pub dash_name: Presence<String>"));
    assert!(source["models.rs"].contains("pub _Lml: Presence<String>"));
    assert!(source["models.rs"].contains("self.type_=Presence::Value(Vec::new())"));
}

#[test]
fn ordered_content_reserved_members_and_versions_reject() {
    let mut b = bundle();
    b.models
        .get_mut("Leaf@default")
        .unwrap()
        .attributes
        .push(string("__lml_content"));
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::ReservedMember
    );
    let mut b = bundle();
    b.models
        .get_mut("Node@default")
        .unwrap()
        .ordered_content
        .as_mut()
        .unwrap()
        .version = 2;
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::InvalidOrderedContent
    );
}

#[test]
fn public_naming_api_matches_static_models_and_rejects_collisions() {
    let b = bundle();
    let names = generator::model_names(&b).unwrap();
    assert_eq!(names["Node@default"], "Node");
    assert_eq!(names["Leaf@default"], "Leaf");
    assert_eq!(generator::member_identifier("wire-name"), "wire_name");
    assert_eq!(generator::member_identifier("type"), "type_");
    assert_eq!(generator::member_identifier("_"), "_Lml");
    let mut b = bundle();
    b.models.get_mut("Leaf@default").unwrap().model = "Node".into();
    assert_eq!(
        generator::model_names(&b).unwrap_err().reason,
        ErrorReason::ReservedMember
    );
}

#[test]
fn rule_only_discriminators_fail_explicitly_instead_of_losing_static_types() {
    let mut b = bundle();
    let rule = KeyRule {
        key: vec!["text".into()],
        to: "text".into(),
        discriminator: Some(Discriminator {
            attribute: "kind".into(),
            cases: BTreeMap::from([("node".into(), "Node@default".into())]),
            strict: false,
        }),
        ..Default::default()
    };
    b.models.get_mut("Leaf@default").unwrap().mappings.json = Some(KeyMapping {
        rules: vec![rule],
        ..Default::default()
    });
    assert_eq!(
        RustEmitter
            .generate_models(&b, &TypeBindings::new())
            .unwrap_err()
            .reason,
        ErrorReason::UnsupportedMapping
    );
}

fn polymorphic(rule_level: bool, attribute_level: bool, tag: Option<Attribute>) -> Bundle {
    let disc = Discriminator {
        attribute: "kind".into(),
        cases: BTreeMap::from([
            ("animal".into(), "Animal@default".into()),
            ("dog".into(), "Dog@default".into()),
        ]),
        strict: false,
    };
    let mut animals = attribute(
        "animals",
        TypeRef::Model {
            id: "Animal@default".into(),
        },
    );
    animals.collection = Collection::Bounded {
        min: 0,
        max: None,
        class_binding: None,
        sort: None,
    };
    animals.discriminator = attribute_level.then(|| disc.clone());
    let mut kennel = model("Kennel", vec![animals]);
    if rule_level {
        kennel.mappings.json = Some(KeyMapping {
            rules: vec![KeyRule {
                key: vec!["animals".into()],
                to: "animals".into(),
                discriminator: Some(disc),
                ..Default::default()
            }],
            ..Default::default()
        });
    }
    let tag = tag.unwrap_or_else(|| string("kind"));
    Bundle {
        lml_bundle: 1,
        roots: vec!["Kennel@default".into()],
        models: BTreeMap::from([
            ("Kennel@default".into(), kennel),
            (
                "Animal@default".into(),
                model("Animal", vec![tag.clone(), string("name")]),
            ),
            (
                "Dog@default".into(),
                model("Dog", vec![tag, string("name")]),
            ),
        ]),
        value_types: BTreeMap::new(),
        capabilities: vec![],
        provenance: None,
    }
}
#[test]
fn ruby_shaped_polymorphism_rule_level_discriminator_with_declared_tag_generates() {
    // Ruby exports the discriminator on the mapping rule only, and requires every
    // case model to declare the tag attribute. Both used to be refused.
    let sources = RustEmitter
        .generate_models(&polymorphic(true, false, None), &TypeBindings::new())
        .unwrap();
    let models = &sources["models.rs"];
    assert!(models.contains("pub enum Kennel_animals_Union"), "{models}");
    assert!(models.contains("Case0(Box<Animal>)") && models.contains("Case1(Box<Dog>)"));
    // The declared tag is an ordinary member checked against the case, not a
    // serde tag that would drop it or emit it twice.
    assert!(models.contains("pub kind: Presence<String>"));
    assert!(models.contains("if t!=\"dog\""));
    let union_at = models.find("pub enum Kennel_animals_Union").unwrap();
    assert!(!models[union_at.saturating_sub(120)..union_at].contains("serde(tag"));
    // The attribute-level declaration alone, and both together, generate the same union.
    for (rule, attr) in [(false, true), (true, true)] {
        let again = RustEmitter
            .generate_models(&polymorphic(rule, attr, None), &TypeBindings::new())
            .unwrap();
        assert_eq!(&again["models.rs"], models);
    }
}
#[test]
fn polymorphism_sources_must_agree_and_the_tag_must_be_a_plain_string() {
    let mut b = polymorphic(true, true, None);
    b.models.get_mut("Kennel@default").unwrap().attributes[0]
        .discriminator
        .as_mut()
        .unwrap()
        .attribute = "other".into();
    let error = RustEmitter
        .generate_models(&b, &TypeBindings::new())
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error.detail.unwrap().contains("disagrees"));
    let integer = attribute(
        "kind",
        TypeRef::Builtin {
            name: BuiltinType::Integer,
        },
    );
    assert_eq!(
        RustEmitter
            .generate_models(
                &polymorphic(true, false, Some(integer)),
                &TypeBindings::new()
            )
            .unwrap_err()
            .reason,
        ErrorReason::UnsupportedMapping
    );
}
fn scalar_member_bundle(
    scalar_members: Vec<TypeRef>,
    discriminator: Option<Discriminator>,
) -> Bundle {
    let mut items = attribute(
        "items",
        TypeRef::Model {
            id: "Animal@default".into(),
        },
    );
    items.collection = Collection::Bounded {
        min: 0,
        max: None,
        class_binding: None,
        sort: None,
    };
    items.scalar_members = Some(Box::new(scalar_members));
    items.discriminator = discriminator;
    Bundle {
        lml_bundle: 1,
        roots: vec!["Kennel@default".into()],
        models: BTreeMap::from([
            ("Kennel@default".into(), model("Kennel", vec![items])),
            (
                "Animal@default".into(),
                model("Animal", vec![string("name")]),
            ),
        ]),
        value_types: BTreeMap::new(),
        capabilities: vec![],
        provenance: None,
    }
}

#[test]
fn scalar_members_without_discriminator_generate_an_untagged_union() {
    let bundle = scalar_member_bundle(
        vec![TypeRef::Builtin {
            name: BuiltinType::String,
        }],
        None,
    );
    let sources = RustEmitter
        .generate_models(&bundle, &TypeBindings::new())
        .unwrap();
    let models = &sources["models.rs"];
    assert!(models.contains("pub enum Kennel_items_Union"), "{models}");
    assert!(models.contains("Case0(Box<Animal>)"));
    assert!(models.contains("Case1(String)"));
    // No discriminator means the model case is untagged: no tag lookup is
    // generated, so object items deserialize directly as the declared model.
    assert!(!models.contains("missing discriminator"), "{models}");
    assert!(!models.contains("payload.get("), "{models}");
}

#[test]
fn scalar_members_require_a_model_attribute_and_a_single_scalar_type() {
    let multi = scalar_member_bundle(
        vec![
            TypeRef::Builtin {
                name: BuiltinType::String,
            },
            TypeRef::Builtin {
                name: BuiltinType::Integer,
            },
        ],
        None,
    );
    let error = RustEmitter
        .generate_models(&multi, &TypeBindings::new())
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error
        .detail
        .unwrap()
        .contains("multiple polymorphic scalar members"));

    let mut scalar_attr = attribute(
        "items",
        TypeRef::Builtin {
            name: BuiltinType::String,
        },
    );
    scalar_attr.scalar_members = Some(Box::new(vec![TypeRef::Builtin {
        name: BuiltinType::String,
    }]));
    let bundle = Bundle {
        lml_bundle: 1,
        roots: vec!["Kennel@default".into()],
        models: BTreeMap::from([("Kennel@default".into(), model("Kennel", vec![scalar_attr]))]),
        value_types: BTreeMap::new(),
        capabilities: vec![],
        provenance: None,
    };
    let error = RustEmitter
        .generate_models(&bundle, &TypeBindings::new())
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error.detail.unwrap().contains("plain model attribute"));
}

#[test]
fn every_reserved_name_is_refused_with_the_name_in_the_detail() {
    for name in generator::RESERVED_NAMES {
        let b = Bundle {
            lml_bundle: 1,
            roots: vec![format!("{name}@default")],
            models: BTreeMap::from([(format!("{name}@default"), model(name, vec![]))]),
            value_types: BTreeMap::new(),
            capabilities: vec![],
            provenance: None,
        };
        let error = generator::model_names(&b).unwrap_err();
        assert_eq!(error.reason, ErrorReason::ReservedMember, "{name}");
        assert!(error.detail.unwrap().contains(name), "{name}");
    }
    // The names a reviewer showed generating a crate that does not compile.
    for name in [
        "Eq",
        "ToString",
        "Value",
        "Map",
        "ContractError",
        "ContractResult",
        "ErrorReason",
    ] {
        assert!(generator::RESERVED_NAMES.contains(&name), "{name}");
    }
}
#[test]
fn registers_sharing_a_model_name_get_deterministic_register_suffixed_names() {
    let mut b = bundle();
    b.models.insert("Leaf@other".into(), {
        let mut m = model("Leaf", vec![string("text")]);
        m.register = "other".into();
        m
    });
    let names = generator::model_names(&b).unwrap();
    assert_eq!(names["Leaf@default"], "Leaf_default_");
    assert_eq!(names["Leaf@other"], "Leaf_other");
    assert_eq!(names["Node@default"], "Node");
    assert_eq!(names, generator::model_names(&b).unwrap());
    // The suffixed names still collide-check against every other model.
    b.models
        .insert("Leaf_other@default".into(), model("Leaf_other", vec![]));
    assert_eq!(
        generator::model_names(&b).unwrap_err().reason,
        ErrorReason::ReservedMember
    );
}
#[test]
fn ruby_builtin_names_map_to_target_types() {
    let generate = |name: BuiltinType| {
        let mut b = bundle();
        b.models.get_mut("Leaf@default").unwrap().attributes[0].value_type =
            TypeRef::Builtin { name };
        RustEmitter.generate_models(&b, &TypeBindings::new())
    };
    for name in [
        BuiltinType::PositiveInteger,
        BuiltinType::NonNegativeInteger,
    ] {
        assert!(generate(name).unwrap()["models.rs"].contains("ExactInteger"));
    }
    assert!(generate(BuiltinType::Reference).is_ok());
    for (name, target) in [
        (BuiltinType::EmailAddress, "LutamlEmailAddress"),
        (BuiltinType::Qname, "LutamlQname"),
        (BuiltinType::IpV4Address, "LutamlIpV4Address"),
        (BuiltinType::IpV6Address, "LutamlIpV6Address"),
        (BuiltinType::Uuid, "LutamlUuid"),
        (BuiltinType::UriReference, "LutamlUriReference"),
        (BuiltinType::DateWithTimezone, "LutamlDateWithTimezone"),
        (
            BuiltinType::DateTimeWithTimezone,
            "LutamlDateTimeWithTimezone",
        ),
        (BuiltinType::DayTimeDuration, "LutamlDayTimeDuration"),
        (BuiltinType::YearMonthDuration, "LutamlYearMonthDuration"),
        (BuiltinType::GYear, "LutamlGYear"),
        (BuiltinType::GYearMonth, "LutamlGYearMonth"),
        (BuiltinType::GMonth, "LutamlGMonth"),
        (BuiltinType::GMonthDay, "LutamlGMonthDay"),
        (BuiltinType::GDay, "LutamlGDay"),
        (BuiltinType::IdRefs, "LutamlIdRefs"),
        (BuiltinType::NmTokens, "LutamlNmTokens"),
    ] {
        let source = generate(name.clone()).unwrap_or_else(|error| panic!("{name:?}: {error:?}"))
            ["models.rs"]
            .clone();
        assert!(source.contains(target), "{name:?} missing {target}");
    }
    let wire: TypeRef =
        serde_json::from_str(r#"{"kind":"builtin","name":"ip_v4_address"}"#).unwrap();
    assert_eq!(
        wire,
        TypeRef::Builtin {
            name: BuiltinType::IpV4Address
        }
    );
}

#[test]
fn custom_initialize_emits_a_named_failing_stub_and_leaves_other_models_unchanged() {
    let marked = RustEmitter
        .generate_models(&bundle(), &TypeBindings::new())
        .unwrap()["models.rs"]
        .clone();
    for needed in [
        "pub const CUSTOM_INITIALIZE: bool = true;",
        "pub fn initialize_stub<A>(_args: A) -> Result<Money, ValidationError>",
        "invalid(\"Money@default\", \"\", \"custom_initialize\")",
        "pub fn construct<A>(args: A)",
        "pub fn construct_with<A, F: FnOnce(A) -> Result<Money, ValidationError>>",
    ] {
        assert!(marked.contains(needed), "missing {needed}");
    }
    // Only the marked model gets the integration point.
    assert_eq!(marked.matches("CUSTOM_INITIALIZE").count(), 1);
    // Without the marker the output is exactly the marked output minus that one block.
    let mut plain = bundle();
    plain
        .models
        .get_mut("Money@default")
        .unwrap()
        .custom_initialize = false;
    let plain = RustEmitter
        .generate_models(&plain, &TypeBindings::new())
        .unwrap()["models.rs"]
        .clone();
    assert!(!plain.contains("CUSTOM_INITIALIZE"));
    let start = marked
        .find("impl Money {\n/// The source model has a handwritten")
        .unwrap();
    let tail = "Ok(value) }\n}\n";
    let end = start + marked[start..].find(tail).unwrap() + tail.len();
    assert_eq!(format!("{}{}", &marked[..start], &marked[end..]), plain);
}

#[test]
fn a_named_value_type_default_is_a_literal_of_its_base_type() {
    let mut b = bundle();
    b.value_types.insert(
        "Lang".into(),
        ValueType {
            base: BuiltinType::String,
            facets: BTreeMap::new(),
        },
    );
    let leaf = b.models.get_mut("Leaf@default").unwrap();
    leaf.attributes[0].value_type = TypeRef::Value { id: "Lang".into() };
    leaf.attributes[0].default = DefaultValue::Present(NeutralValue::String("en".into()));
    let bindings = TypeBindings::from([(
        "Lang".to_string(),
        TypeBinding {
            rust_type: "String".into(),
            codec: None,
        },
    )]);
    let models = RustEmitter.generate_models(&b, &bindings).unwrap();
    assert!(models["models.rs"].contains(r#"\"en\""#));
    // A literal of the wrong base type is still refused.
    b.models.get_mut("Leaf@default").unwrap().attributes[0].default =
        DefaultValue::Present(NeutralValue::Boolean(true));
    assert_eq!(
        RustEmitter
            .generate_models(&b, &bindings)
            .unwrap_err()
            .reason,
        ErrorReason::NonSerializableDefault
    );
}

#[test]
fn a_source_attribute_named_like_the_provenance_member_is_refused_by_name() {
    let mut b = bundle();
    b.models.get_mut("Leaf@default").unwrap().attributes[0].name = "__lml_applied".into();
    let error = RustEmitter
        .generate_models(&b, &TypeBindings::new())
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::ReservedMember);
    assert_eq!(error.attribute.as_deref(), Some("__lml_applied"));
}

#[test]
fn unions_and_nested_models_recurse_in_apply_defaults() {
    let text = RustEmitter
        .generate_models(&bundle(), &TypeBindings::new())
        .unwrap()["models.rs"]
        .clone();
    assert!(text.contains("_Union { pub fn apply_defaults(&mut self)"));
    assert!(text.contains("v.apply_defaults()?"));
}
