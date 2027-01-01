//! Portable Liquid drop projection (#138): the Ruby-matched subset of
//! `Lutaml::Model::Liquefiable` drops (spec/lutaml/model/
//! liquid_compatibility_spec.rb and liquid/indexed_access_spec.rb at the
//! pinned Ruby baseline).
#![cfg(feature = "generator")]

use lutaml_rs::contracts::ErrorReason;
use lutaml_rs::portable::{
    dispatch_liquid_index_access, liquid_drop, liquid_fetch, liquid_fetch_key, liquid_index_fetch,
    render_liquid_template, DropMappings, IndexedAccess, LiquidBindings, LiquidIndexAccess,
    LiquidIndexBindings, LiquidKey, LiquidTemplateRenderer, PortableDeclaration,
};
use lutaml_rs::value::Value;
use serde_json::json;

fn bundle() -> String {
    let string = json!({"kind": "builtin", "name": "string"});
    let model = |name: &str, attributes: serde_json::Value| {
        json!({
            "lml": 2,
            "model": name,
            "register": "default",
            "attributes": attributes,
            "mappings": {"json": {"rules": []}}
        })
    };
    json!({
        "lml_bundle": 1,
        "roots": [
            "Container@default",
            "Detail@default",
            "Item@default",
            "ItemContainer@default",
            "MappedWidget@default",
            "Widget@default"
        ],
        "capabilities": ["json"],
        "value_types": {},
        "models": {
            "Widget@default": model("Widget", json!([
                {"name": "label", "type": string},
                {"name": "count", "type": {"kind": "builtin", "name": "integer"}}
            ])),
            "Detail@default": model("Detail", json!([
                {"name": "color", "type": string}
            ])),
            "Container@default": model("Container", json!([
                {"name": "title", "type": string},
                {"name": "detail", "type": {"kind": "model", "id": "Detail@default"}}
            ])),
            "Item@default": model("Item", json!([
                {"name": "name", "type": string}
            ])),
            "ItemContainer@default": model("ItemContainer", json!([
                {"name": "items", "type": {"kind": "model", "id": "Item@default"},
                 "collection": {"min": 0, "max": null}}
            ])),
            "MappedWidget@default": model("MappedWidget", json!([
                {"name": "path", "type": string},
                {"name": "source", "type": string}
            ]))
        }
    })
    .to_string()
}

fn declaration() -> lutaml_rs::portable::MaterializedDeclaration {
    PortableDeclaration::load_json(&bundle())
        .unwrap()
        .materialize()
        .unwrap()
}

#[test]
fn drop_exposes_declared_attributes_and_matches_liquid_method_access() {
    let declaration = declaration();
    let bindings = LiquidBindings::new();
    let data = Value::parse_json(r#"{"label":"Sprocket","count":3}"#).unwrap();
    let drop = liquid_drop(&declaration, &bindings, "Widget@default", &data).unwrap();
    assert_eq!(
        drop,
        Value::parse_json(r#"{"label":"Sprocket","count":3}"#).unwrap()
    );
    assert_eq!(liquid_fetch(&drop, "label"), Value::string("Sprocket"));
    assert_eq!(liquid_fetch(&drop, "count"), Value::number("3"));
    // Liquid drop lookup of an unknown method/key yields nil.
    assert_eq!(liquid_fetch(&drop, "missing"), Value::null());
    // Absent attributes are exposed as nil, matching Ruby's nil attributes.
    let drop = liquid_drop(
        &declaration,
        &bindings,
        "Widget@default",
        &Value::object([] as [(&str, Value); 0]),
    )
    .unwrap();
    assert_eq!(
        drop,
        Value::parse_json(r#"{"label":null,"count":null}"#).unwrap()
    );
}

#[test]
fn nested_models_and_collections_liquefy_recursively() {
    let declaration = declaration();
    let bindings = LiquidBindings::new();
    let container = Value::parse_json(r#"{"title":"Box","detail":{"color":"blue"}}"#).unwrap();
    let drop = liquid_drop(&declaration, &bindings, "Container@default", &container).unwrap();
    assert_eq!(
        liquid_fetch(&liquid_fetch(&drop, "detail"), "color"),
        Value::string("blue")
    );
    let items = Value::parse_json(r#"{"items":[{"name":"Alpha"},{"name":"Beta"}]}"#).unwrap();
    let drop = liquid_drop(&declaration, &bindings, "ItemContainer@default", &items).unwrap();
    let list = drop.get("items").and_then(Value::as_array).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(liquid_fetch(&list[0], "name"), Value::string("Alpha"));
    assert_eq!(liquid_fetch(&list[1], "name"), Value::string("Beta"));
}

#[test]
fn declarative_alias_mappings_expose_declared_attributes_only() {
    let declaration = declaration();
    let bindings = LiquidBindings::from_json(
        r#"{"MappedWidget@default":{"full_path":"path","source_copy":"source"}}"#,
    )
    .unwrap();
    let data = Value::parse_json(r#"{"path":"index.xml","source":"Hello"}"#).unwrap();
    let drop = liquid_drop(&declaration, &bindings, "MappedWidget@default", &data).unwrap();
    assert_eq!(liquid_fetch(&drop, "full_path"), Value::string("index.xml"));
    assert_eq!(liquid_fetch(&drop, "source_copy"), Value::string("Hello"));
    assert_eq!(liquid_fetch(&drop, "path"), Value::string("index.xml"));
    assert_eq!(
        bindings.mappings("MappedWidget@default"),
        Some(&DropMappings::new([
            ("full_path", "path"),
            ("source_copy", "source")
        ]))
    );

    // Ruby's `liquid { map "key", to: :computed_path }` targets an arbitrary
    // Ruby method; that is outside the portable attribute-only subset.
    let mut host = LiquidBindings::new();
    host.insert(
        "MappedWidget@default",
        DropMappings::new([("full_path", "computed_path")]),
    );
    let error = liquid_drop(&declaration, &host, "MappedWidget@default", &data).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    let detail = error.detail.as_deref().unwrap();
    assert!(detail.contains("refused clause model.liquid:"), "{detail}");
    assert!(detail.contains("computed_path"), "{detail}");
}

#[test]
fn drop_mappings_reject_empty_keys_and_unknown_models() {
    let declaration = declaration();
    let mut bindings = LiquidBindings::new();
    bindings.insert("Widget@default", DropMappings::new([("", "label")]));
    let data = Value::parse_json(r#"{"label":"x","count":1}"#).unwrap();
    let error = liquid_drop(&declaration, &bindings, "Widget@default", &data).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("refused clause model.liquid:"));

    let error = liquid_drop(
        &declaration,
        &LiquidBindings::new(),
        "Missing@default",
        &data,
    )
    .unwrap_err();
    assert_eq!(error.reason, ErrorReason::DanglingReference);
    // Non-object drop data is refused rather than guessed.
    let error = liquid_drop(
        &declaration,
        &LiquidBindings::new(),
        "Widget@default",
        &Value::array([]),
    )
    .unwrap_err();
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert!(LiquidBindings::from_json("[]").is_err());
}

fn indexed_drop() -> Value {
    let declaration = declaration();
    let data =
        Value::parse_json(r#"{"items":[{"name":"alpha"},{"name":"beta"},{"name":"gamma"}]}"#)
            .unwrap();
    liquid_drop(
        &declaration,
        &LiquidBindings::new(),
        "ItemContainer@default",
        &data,
    )
    .unwrap()
}

#[test]
fn indexed_access_bindings_resolve_integer_and_string_keys() {
    let declaration = declaration();
    let bindings = LiquidIndexBindings::from_json(
        r#"{"ItemContainer@default":{"collection":"items","key_attribute":"name"}}"#,
    )
    .unwrap();
    assert_eq!(
        bindings.get("ItemContainer@default"),
        Some(&IndexedAccess::new("items").with_key_attribute("name"))
    );
    let drop = indexed_drop();
    let fetch = |key: LiquidKey| {
        liquid_index_fetch(
            &declaration,
            &bindings,
            "ItemContainer@default",
            &drop,
            &key,
        )
        .unwrap()
    };
    // The Ruby indexed-access spec resolves string keys through [] and
    // integer keys as collection indices.
    assert_eq!(
        liquid_fetch(&fetch(LiquidKey::name("alpha")), "name"),
        Value::string("alpha")
    );
    assert_eq!(
        liquid_fetch(&fetch(LiquidKey::index(0)), "name"),
        Value::string("alpha")
    );
    assert_eq!(
        liquid_fetch(&fetch(LiquidKey::index(2)), "name"),
        Value::string("gamma")
    );
    assert_eq!(fetch(LiquidKey::name("nonexistent")), Value::null());
    assert_eq!(fetch(LiquidKey::index(99)), Value::null());
    assert_eq!(fetch(LiquidKey::index(-1)), fetch(LiquidKey::index(2)));
    // Declared attributes remain directly accessible alongside indexed lookup.
    assert_eq!(
        liquid_fetch(&drop, "items")
            .as_array()
            .map(|items| items.len()),
        Some(3)
    );
    // Bracket fetch by key over the projected drop: arrays take indices and
    // objects take names; unknown keys yield nil.
    let items = liquid_fetch(&drop, "items");
    assert_eq!(
        liquid_fetch_key(&items, &LiquidKey::index(1)),
        Value::parse_json(r#"{"name":"beta"}"#).unwrap()
    );
    assert_eq!(
        liquid_fetch_key(&items, &LiquidKey::index(9)),
        Value::null()
    );
    assert_eq!(
        liquid_fetch_key(&drop, &LiquidKey::name("missing")),
        Value::null()
    );
}

#[test]
fn indexed_access_refuses_unbound_shapes_by_clause() {
    let declaration = declaration();
    let drop = indexed_drop();
    // Without a binding the portable behaviour matches a plain Liquid drop:
    // an unknown bracket key resolves to nil.
    assert_eq!(
        liquid_index_fetch(
            &declaration,
            &LiquidIndexBindings::new(),
            "ItemContainer@default",
            &drop,
            &LiquidKey::name("alpha")
        )
        .unwrap(),
        Value::null()
    );

    // String keys need a declared key attribute; a Ruby-defined [] method is
    // a host callback.
    let mut no_key = LiquidIndexBindings::new();
    no_key.insert("ItemContainer@default", IndexedAccess::new("items"));
    let error = liquid_index_fetch(
        &declaration,
        &no_key,
        "ItemContainer@default",
        &drop,
        &LiquidKey::name("alpha"),
    )
    .unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    let detail = error.detail.as_deref().unwrap();
    assert!(
        detail.contains("refused clause liquid.indexed-access:"),
        "{detail}"
    );
    assert!(detail.contains("key_attribute"), "{detail}");
    // Integer lookup still works without a key attribute.
    assert_eq!(
        liquid_fetch(
            &liquid_index_fetch(
                &declaration,
                &no_key,
                "ItemContainer@default",
                &drop,
                &LiquidKey::index(0)
            )
            .unwrap(),
            "name"
        ),
        Value::string("alpha")
    );

    // A binding naming a missing/non-collection attribute is refused by name.
    let mut widget = LiquidIndexBindings::new();
    widget.insert("Widget@default", IndexedAccess::new("label"));
    let widget_drop = liquid_drop(
        &declaration,
        &LiquidBindings::new(),
        "Widget@default",
        &Value::parse_json(r#"{"label":"x","count":1}"#).unwrap(),
    )
    .unwrap();
    let error = liquid_index_fetch(
        &declaration,
        &widget,
        "Widget@default",
        &widget_drop,
        &LiquidKey::index(0),
    )
    .unwrap_err();
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("refused clause liquid.indexed-access:"));
    let mut missing = LiquidIndexBindings::new();
    missing.insert("Widget@default", IndexedAccess::new("ghost"));
    let error = liquid_index_fetch(
        &declaration,
        &missing,
        "Widget@default",
        &widget_drop,
        &LiquidKey::index(0),
    )
    .unwrap_err();
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("refused clause liquid.indexed-access:"));

    // Bindings parse strictly.
    assert!(LiquidIndexBindings::from_json("[]").is_err());
    assert!(LiquidIndexBindings::from_json(r#"{"M":{"key_attribute":"name"}}"#).is_err());
    assert!(LiquidIndexBindings::from_json(r#"{"M":{"collection":"items","extra":1}}"#).is_err());
    assert!(
        LiquidIndexBindings::from_json(r#"{"M":{"collection":"items","key_attribute":1}}"#)
            .is_err()
    );
}

#[test]
fn custom_drop_classes_refuse_with_the_named_clause() {
    let declaration = declaration();
    let mut bindings = LiquidBindings::new();
    bindings.set_custom_drop("Widget@default", "MyWidgetDrop");
    assert_eq!(bindings.custom_drop("Widget@default"), Some("MyWidgetDrop"));
    let data = Value::parse_json(r#"{"label":"x","count":1}"#).unwrap();
    let error = liquid_drop(&declaration, &bindings, "Widget@default", &data).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    let detail = error.detail.as_deref().unwrap();
    assert!(
        detail.contains("refused clause liquid.custom-drop:"),
        "{detail}"
    );
    assert!(detail.contains("MyWidgetDrop"), "{detail}");
    // The same model still projects with declarations only.
    assert!(liquid_drop(
        &declaration,
        &LiquidBindings::new(),
        "Widget@default",
        &data
    )
    .is_ok());
}

/// A concrete host renderer implementing the callback contract: substitutes
/// `{{ drop.attr }}` references from the projected context. Real Liquid
/// template semantics (filters, tags, includes) belong to the Liquid host.
struct FieldRenderer;

impl LiquidTemplateRenderer for FieldRenderer {
    fn render(&self, template: &str, context: &Value) -> Result<String, String> {
        let mut out = template.to_owned();
        if let Some(rest) = template.strip_prefix("{{ ") {
            if let Some(field) = rest.strip_suffix(" }}") {
                let mut parts = field.split('.');
                let mut current = context;
                for part in &mut parts {
                    match current.get(part) {
                        Some(value) => current = value,
                        None => return Ok(String::new()),
                    }
                }
                out = match current {
                    Value::String(text) => text.clone(),
                    Value::Number(number) => number.clone(),
                    other => other.to_json_string(),
                };
            }
        }
        if template.contains("<error>") {
            return Err("render failure".to_owned());
        }
        Ok(out)
    }
}

/// A concrete host indexed-access callback for the Ruby-defined `[]` method.
struct ItemsCallback;

impl LiquidIndexAccess for ItemsCallback {
    fn liquid_fetch(&self, drop: &Value, key: &LiquidKey) -> Result<Value, String> {
        let items = drop
            .get("items")
            .and_then(Value::as_array)
            .ok_or("missing items")?;
        match key {
            LiquidKey::Index(index) => Ok(array_lookup(items, *index)),
            LiquidKey::Name(name) => Ok(items
                .iter()
                .find(|item| item.get("name").and_then(Value::as_str) == Some(name.as_str()))
                .cloned()
                .unwrap_or(Value::Null)),
        }
    }
}

fn array_lookup(items: &[Value], index: i64) -> Value {
    let at = if index >= 0 {
        usize::try_from(index).ok()
    } else {
        items
            .len()
            .checked_sub(usize::try_from(index.unsigned_abs()).unwrap_or(usize::MAX))
    };
    at.and_then(|at| items.get(at))
        .cloned()
        .unwrap_or(Value::Null)
}

#[test]
fn template_rendering_dispatches_to_the_host_callback_or_refuses() {
    let context = Value::parse_json(r#"{"drop":{"label":"Sprocket"}}"#).unwrap();
    let error = render_liquid_template(None, "{{ drop.label }}", &context).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    let detail = error.detail.as_deref().unwrap();
    assert!(
        detail.contains("refused clause liquid.template:"),
        "{detail}"
    );

    let rendered =
        render_liquid_template(Some(&FieldRenderer), "{{ drop.label }}", &context).unwrap();
    assert_eq!(rendered, "Sprocket");
    let error = render_liquid_template(Some(&FieldRenderer), "<error>", &context).unwrap_err();
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("refused clause liquid.template:"));
}

#[test]
fn indexed_access_callbacks_dispatch_or_refuse() {
    let drop = indexed_drop();
    let error = dispatch_liquid_index_access(None, &drop, &LiquidKey::name("alpha")).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("refused clause liquid.indexed-access:"));
    let found = dispatch_liquid_index_access(Some(&ItemsCallback), &drop, &LiquidKey::name("beta"))
        .unwrap();
    assert_eq!(liquid_fetch(&found, "name"), Value::string("beta"));
    let indexed =
        dispatch_liquid_index_access(Some(&ItemsCallback), &drop, &LiquidKey::index(2)).unwrap();
    assert_eq!(liquid_fetch(&indexed, "name"), Value::string("gamma"));
}
