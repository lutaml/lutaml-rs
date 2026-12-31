//! LML executor parity tests ported from the Ruby `Lutaml::Lml::Executor`
//! specs: CSV/XML imports and exports, collection condition validation and the
//! end-to-end import/validate/export flow.

use lutaml_rs::lml::executor::{evaluate_collection, run_executor};
use lutaml_rs::lml::{LmlCollection, LmlRuntime, ModelInstance, ModelValue};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn temp_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!(
        "lutaml-rs-lml-exec-{}-{}-{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    path
}

fn instance(class_name: &str, fields: &[(&str, ModelValue)]) -> ModelInstance {
    let map: BTreeMap<String, ModelValue> = fields
        .iter()
        .map(|(name, value)| ((*name).to_string(), value.clone()))
        .collect();
    ModelInstance::from_map(class_name, map)
}

fn collection(validations: &[&str]) -> LmlCollection {
    LmlCollection {
        name: Some("test".into()),
        includes: Vec::new(),
        validations: validations.iter().map(|value| value.to_string()).collect(),
    }
}

fn evaluate(condition: &str, instances: &[ModelInstance]) -> Vec<String> {
    evaluate_collection(&collection(&[condition]), instances)
}

fn item_class() -> Vec<ModelInstance> {
    vec![
        instance(
            "Item",
            &[
                ("name", ModelValue::string("A")),
                ("components", ModelValue::list(vec![ModelValue::integer(1)])),
            ],
        ),
        instance(
            "Item",
            &[
                ("name", ModelValue::string("B")),
                (
                    "components",
                    ModelValue::list(vec![ModelValue::integer(1), ModelValue::integer(2)]),
                ),
            ],
        ),
    ]
}

#[test]
fn count_conditions_match_ruby_condition_evaluator() {
    let items = item_class();
    assert!(evaluate("count >= 2", &items).is_empty());
    assert!(evaluate("count == 2", &items).is_empty());
    assert!(evaluate("count <= 10", &items).is_empty());
    assert!(evaluate("count > 1", &items).is_empty());
    assert!(evaluate("count < 5", &items).is_empty());
    let errors = evaluate("count >= 5", &items);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("count >= 5"), "{}", errors[0]);
    assert!(errors[0].contains("got 2"), "{}", errors[0]);
    assert!(errors[0].starts_with("Validation failed: "));
    let errors = evaluate("count > 2", &items);
    assert!(errors[0].contains("count > 2"));
    let errors = evaluate("count < 2", &items);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("count < 2"));
    // `count != 3` is not in the count operator charset.
    let errors = evaluate("count != 3", &items);
    assert!(errors[0].contains("Unsupported condition"));
    let errors = evaluate("unknown_thing", &items);
    assert!(errors[0].contains("Unsupported condition"));
    assert!(evaluate_collection(&collection(&[]), &items).is_empty());
}

#[test]
fn block_conditions_support_all_and_any_predicates() {
    let items = item_class();
    assert!(evaluate("all? { |i| i.components.count > 0 }", &items).is_empty());
    let failing = vec![
        instance(
            "Item",
            &[
                ("name", ModelValue::string("A")),
                ("components", ModelValue::list(vec![ModelValue::integer(1)])),
            ],
        ),
        instance(
            "Item",
            &[
                ("name", ModelValue::string("B")),
                ("components", ModelValue::list(vec![])),
            ],
        ),
    ];
    let errors = evaluate("all? { |i| i.components.count > 0 }", &failing);
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].contains("failed for at least one instance"),
        "{}",
        errors[0]
    );
    assert!(evaluate("any? { |i| i.name == \"B\" }", &items).is_empty());
    let errors = evaluate("any? { |i| i.name == \"Z\" }", &items);
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].contains("failed for all instance"),
        "{}",
        errors[0]
    );
    assert!(evaluate("all? { |i| i.components.count >= 1 }", &items).is_empty());
    assert!(evaluate("all? { |i| i.name != \"X\" }", &items).is_empty());
    let errors = evaluate("all? { we fubar }", &items);
    assert!(
        errors[0].contains("Invalid block condition"),
        "{}",
        errors[0]
    );
    let errors = evaluate("all? { |i| i.value \"missing-op\" }", &items);
    assert!(errors[0].contains("Unsupported predicate"), "{}", errors[0]);
    let errors = evaluate("all? { |i| i.value == bareword }", &items);
    assert!(errors[0].contains("Unsupported literal"), "{}", errors[0]);
    let errors = evaluate("all? { |x| x.value > 5 }", &items);
    assert!(errors[0].contains("must reference i"), "{}", errors[0]);
    let errors = evaluate("all? { |i| i.missing_attribute == 1 }", &items);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("failed for at least one instance"));
}

#[test]
fn block_condition_literals_and_nested_paths_match_ruby() {
    let value = |text: &str| {
        vec![instance(
            "Item",
            &[("value", ModelValue::integer(text.parse().unwrap()))],
        )]
    };
    assert!(evaluate("all? { |i| i.value > 5 }", &value("10")).is_empty());
    assert_eq!(evaluate("all? { |i| i.value > 5 }", &value("5")).len(), 1);
    assert!(evaluate("all? { |i| i.value < 100 }", &value("99")).is_empty());
    assert!(evaluate("all? { |i| i.value <= 10 }", &value("10")).is_empty());
    assert!(evaluate("all? { |i| i.value != 0 }", &value("1")).is_empty());
    assert_eq!(evaluate("all? { |i| i.value != 0 }", &value("0")).len(), 1);

    let score = vec![instance(
        "Item",
        &[("score", ModelValue::Number("2.0".into()))],
    )];
    assert!(evaluate("all? { |i| i.score >= 1.5 }", &score).is_empty());
    let label = vec![instance("Item", &[("label", ModelValue::string("ready"))])];
    assert!(evaluate("all? { |i| i.label == 'ready' }", &label).is_empty());
    let active = vec![instance("Item", &[("active", ModelValue::boolean(true))])];
    assert!(evaluate("all? { |i| i.active == true }", &active).is_empty());
    let inactive = vec![instance("Item", &[("active", ModelValue::boolean(false))])];
    assert!(evaluate("all? { |i| i.active == false }", &inactive).is_empty());
    let parent_nil = vec![instance("Item", &[("parent", ModelValue::Null)])];
    assert!(evaluate("all? { |i| i.parent == nil }", &parent_nil).is_empty());
    assert!(evaluate("all? { |i| i.parent == null }", &parent_nil).is_empty());
    assert!(evaluate(
        "all? { |i| i.score > -1 }",
        &[instance("Item", &[("score", ModelValue::integer(0))])]
    )
    .is_empty());

    let leaf = || ModelValue::instance(instance("Inner", &[("name", ModelValue::string("leaf"))]));
    let middle = || ModelValue::instance(instance("Middle", &[("inner", leaf())]));
    let outer = || ModelValue::instance(instance("Outer", &[("middle", middle())]));
    let nested = vec![instance("Item", &[("outer", outer())])];
    assert!(evaluate(
        "all? { |i| i.outer.middle.inner.name == \"leaf\" }",
        &nested
    )
    .is_empty());
    let other =
        || ModelValue::instance(instance("Inner", &[("name", ModelValue::string("other"))]));
    let other_middle = || ModelValue::instance(instance("Middle", &[("inner", other())]));
    let other_outer = || ModelValue::instance(instance("Outer", &[("middle", other_middle())]));
    let other_nested = vec![instance("Item", &[("outer", other_outer())])];
    assert_eq!(
        evaluate(
            "all? { |i| i.outer.middle.inner.name == \"leaf\" }",
            &other_nested
        )
        .len(),
        1
    );
}

#[test]
fn csv_import_and_export_round_trip_instances() {
    let input = temp_path("components.csv");
    let output = temp_path("components-out.csv");
    std::fs::write(
        &input,
        "id,name,type,quantity\nCPU001,CPU,electronic,1\nGPU001,GPU,electronic,2\nRAM001,RAM,electronic,4\n",
    )
    .unwrap();
    let source = format!(
        r#"
models Catalog {{
  class Component {{
    attribute id, String
    attribute name, String
    attribute type, String
    attribute quantity, String
  }}
}}
instances {{
  import {{
    csv "{}" {{
      map_to Component
      columns {{
        id = "id"
        name = "name"
        type = "type"
        quantity = "quantity"
      }}
    }}
  }}
  export {{
    format csv {{
      file "{}"
    }}
  }}
}}
"#,
        input.display(),
        output.display()
    );
    let runtime = LmlRuntime::from_lml(&source).unwrap();
    let result = run_executor(&runtime).unwrap();
    assert_eq!(result.instances.len(), 3);
    let first = &result.instances[0];
    assert_eq!(first.get("id").and_then(ModelValue::as_str), Some("CPU001"));
    assert_eq!(first.get("name").and_then(ModelValue::as_str), Some("CPU"));
    assert_eq!(
        result.instances[2]
            .get("quantity")
            .and_then(ModelValue::as_str),
        Some("4")
    );
    let written = std::fs::read_to_string(&output).unwrap();
    assert!(written.contains("id,name,type,quantity"), "{written}");
    assert!(written.contains("CPU001,CPU,electronic,1"), "{written}");
    assert!(written.contains("RAM001,RAM,electronic,4"), "{written}");

    // Renamed columns map by header; unmapped attributes stay absent.
    let renamed = format!(
        r#"
models Catalog {{
  class Component {{
    attribute id, String
    attribute name, String
    attribute type, String
  }}
}}
instances {{
  import {{
    csv "{}" {{
      map_to Component
      columns {{
        id = "name"
        name = "id"
      }}
    }}
  }}
}}
"#,
        input.display()
    );
    let runtime = LmlRuntime::from_lml(&renamed).unwrap();
    let result = run_executor(&runtime).unwrap();
    assert_eq!(result.instances.len(), 3);
    assert_eq!(
        result.instances[0].get("id").and_then(ModelValue::as_str),
        Some("CPU")
    );
    assert_eq!(result.instances[0].get("type"), None);

    // Missing file, empty attributes and missing map_to are no-ops.
    for body in [
        format!(
            "csv \"{}\" {{ map_to Component }}",
            "/nonexistent/path.csv".to_string()
        ),
        format!("csv \"{}\" {{ }}", input.display()),
        format!(
            "csv \"{}\" {{ columns {{ id = \"id\" }} }}",
            input.display()
        ),
    ] {
        let source = format!(
            "models Catalog {{ class Component {{ attribute id, String }} }}\ninstances {{ import {{ {body} }} }}"
        );
        let runtime = LmlRuntime::from_lml(&source).unwrap();
        assert!(run_executor(&runtime).unwrap().instances.is_empty());
    }
    let _ = std::fs::remove_file(&input);
    let _ = std::fs::remove_file(&output);
}

#[test]
fn xml_import_validation_and_export_end_to_end() {
    let input = temp_path("products.xml");
    let output = temp_path("products_out.xml");
    std::fs::write(
        &input,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Products>
  <Product><id>P001</id><name>Widget</name><price>9.99</price></Product>
  <Product><id>P002</id><name>Gadget</name><price>14.50</price></Product>
</Products>
"#,
    )
    .unwrap();
    let source = format!(
        r#"
models Catalog {{
  class Product {{
    attribute id {{ type String }}
    attribute name {{ type String }}
    attribute price {{ type String }}
  }}
}}
instances {{
  collection "all_products" {{
    validation {{
      condition "count >= 2"
    }}
  }}
  import {{
    xml "{}" {{
      map_to Product
      where "/Products/Product"
    }}
  }}
  export {{
    format xml {{
      file "{}"
      root "Products"
      indent true
    }}
  }}
}}
"#,
        input.display(),
        output.display()
    );
    let runtime = LmlRuntime::from_lml(&source).unwrap();
    let result = run_executor(&runtime).unwrap();
    assert_eq!(result.instances.len(), 2);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.instances[0].get("id").and_then(ModelValue::as_str),
        Some("P001")
    );
    assert_eq!(
        result.instances[0].get("name").and_then(ModelValue::as_str),
        Some("Widget")
    );
    assert_eq!(
        result.instances[1].get("id").and_then(ModelValue::as_str),
        Some("P002")
    );
    let written = std::fs::read_to_string(&output).unwrap();
    assert!(written.contains("<Products>"), "{written}");
    assert!(written.contains("<id>P001</id>"), "{written}");
    assert!(written.contains("<name>Widget</name>"), "{written}");
    assert!(written.contains("<id>P002</id>"), "{written}");
    assert!(written.contains("</Products>"), "{written}");

    // Default selector `/*/*` and default root `<Class>s`, unindented.
    let output_default = temp_path("products-default.xml");
    let source = format!(
        r#"
models Catalog {{
  class Product {{
    attribute id, String
    attribute name, String
  }}
}}
instances {{
  import {{
    xml "{}" {{
      map_to Product
    }}
  }}
  export {{
    format xml {{
      file "{}"
      indent false
    }}
  }}
}}
"#,
        input.display(),
        output_default.display()
    );
    let runtime = LmlRuntime::from_lml(&source).unwrap();
    let result = run_executor(&runtime).unwrap();
    assert_eq!(result.instances.len(), 2);
    let written = std::fs::read_to_string(&output_default).unwrap();
    assert!(written.contains("<Products><Product>"), "{written}");
    assert!(written.contains("<name>Gadget</name>"), "{written}");

    // Validation failures are collected but do not stop export.
    let failed = format!(
        r#"
models Catalog {{ class Product {{ attribute id, String }} }}
instances {{
  collection "all_products" {{ validation {{ condition "count >= 5" }} }}
  import {{ xml "{}" {{ map_to Product where "/Products/Product" }} }}
}}
"#,
        input.display()
    );
    let runtime = LmlRuntime::from_lml(&failed).unwrap();
    let result = run_executor(&runtime).unwrap();
    assert_eq!(result.instances.len(), 2);
    assert_eq!(result.errors.len(), 1);
    assert!(result.errors[0].contains("count >= 5"));
    assert!(result.errors[0].contains("got 2"));

    // Missing file, no map_to and unknown adapter behaviour.
    let missing = LmlRuntime::from_lml(
        r#"models M { class P { attribute id, String } }
instances { import { xml "/nonexistent/products.xml" { map_to P } } }"#,
    )
    .unwrap();
    assert!(run_executor(&missing).unwrap().instances.is_empty());
    let unknown = LmlRuntime::from_lml(
        r#"models M { class P { attribute id, String } }
instances { import { yaml "x.yaml" { map_to P } } }"#,
    )
    .unwrap();
    let error = run_executor(&unknown).unwrap_err();
    assert!(
        error.to_string().contains("No adapter registered"),
        "{error}"
    );
    let no_map_to = format!(
        "models M {{ class P {{ attribute id, String }} }}\ninstances {{ import {{ xml \"{}\" {{ where \"/Products/Product\" }} }} }}",
        input.display()
    );
    let runtime = LmlRuntime::from_lml(&no_map_to).unwrap();
    assert!(run_executor(&runtime).unwrap().instances.is_empty());
    let _ = std::fs::remove_file(&input);
    let _ = std::fs::remove_file(&output);
    let _ = std::fs::remove_file(&output_default);
}
