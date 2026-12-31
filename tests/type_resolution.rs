//! Portable type resolution contexts (#140): the Rust counterpart of Ruby's
//! `TypeRegistry` / `TypeContext` / `TypeResolver` (spec/lutaml/model/
//! type_resolver_spec.rb and type_context_spec.rb at the pinned Ruby baseline).
use lutaml_rs::contracts::{BuiltinType, TypeRef};
use lutaml_rs::resolution::{
    ResolutionError, TypeContext, TypeRegistry, TypeResolver, TypeSubstitution,
};

fn model(id: &str) -> TypeRef {
    TypeRef::Model { id: id.into() }
}

fn string() -> TypeRef {
    TypeRef::Builtin {
        name: BuiltinType::String,
    }
}

fn integer() -> TypeRef {
    TypeRef::Builtin {
        name: BuiltinType::Integer,
    }
}

#[test]
fn default_context_resolves_builtin_types() {
    let context = TypeContext::default_context();
    assert_eq!(context.id(), "default");
    assert!(!context.has_fallbacks());
    assert!(context.substitutions().is_empty());
    assert!(context.has_type("string"));
    assert!(context.has_type("integer"));
    assert!(context.has_type("boolean"));
    assert!(context.has_type("date"));
    assert_eq!(
        TypeResolver::resolve("string", Some(&context)),
        Ok(string())
    );
    assert_eq!(
        TypeResolver::resolve(":integer", Some(&context)),
        Ok(integer())
    );
    assert_eq!(
        TypeResolver::resolve("boolean", Some(&context)),
        Ok(TypeRef::Builtin {
            name: BuiltinType::Boolean
        })
    );
    // Ruby `Type.const_get` fallback for CamelCase names.
    assert_eq!(
        TypeResolver::resolve("Decimal", Some(&context)),
        Ok(TypeRef::Builtin {
            name: BuiltinType::Decimal
        })
    );
    assert_eq!(
        TypeResolver::resolve("DateTime", None),
        Ok(TypeRef::Builtin {
            name: BuiltinType::DateTime
        })
    );
    // Legacy builtin registry entries outside TYPE_CODES remain resolvable.
    assert_eq!(
        TypeResolver::resolve("rational", Some(&context)),
        Ok(TypeRef::Builtin {
            name: BuiltinType::Rational
        })
    );
}

#[test]
fn isolated_context_has_only_its_own_registered_names() {
    let mut registry = TypeRegistry::new();
    registry.register(":custom", model("Custom@default"));
    let context = TypeContext::isolated("my_app", registry);
    assert_eq!(context.id(), "my_app");
    assert!(!context.has_fallbacks());
    assert!(context.has_type("custom"));
    // Isolated contexts do not inherit builtins into their own registry.
    assert!(!context.has_type("string"));
    assert_eq!(
        TypeResolver::resolve("custom", Some(&context)),
        Ok(model("Custom@default"))
    );
    assert_eq!(
        TypeResolver::resolve_or_nil("custom", Some(&context)),
        Some(model("Custom@default"))
    );
    assert!(TypeResolver::resolvable("custom", Some(&context)));
    assert_eq!(
        TypeResolver::resolve_or_nil("unknown", Some(&context)),
        None
    );
    assert!(!TypeResolver::resolvable("unknown", Some(&context)));
}

#[test]
fn unknown_type_error_names_the_context_and_available_types() {
    let mut registry = TypeRegistry::new();
    registry.register("string", string());
    registry.register("integer", integer());
    let context = TypeContext::isolated("my_context", registry);
    let error = TypeResolver::resolve("unknown", Some(&context)).unwrap_err();
    assert_eq!(
        error,
        ResolutionError {
            name: "unknown".into(),
            context_id: Some("my_context".into()),
            available_types: vec!["integer".into(), "string".into()],
        }
    );
    let message = error.to_string();
    assert!(message.contains("my_context"), "{message}");
    assert!(message.contains("integer, string"), "{message}");
    // Without a context there are no available names.
    let error = TypeResolver::resolve("missing", None).unwrap_err();
    assert_eq!(error.context_id, None);
    assert!(error.available_types.is_empty());
}

#[test]
fn derived_context_resolves_fallbacks_in_order_and_prefers_primary() {
    let mut primary = TypeRegistry::new();
    primary.register("primary", model("Primary@default"));
    let mut fallback = TypeRegistry::new();
    fallback.register("fallback_type", model("Fallback@default"));
    let fallback_context = TypeContext::isolated("fallback", fallback);
    let context = TypeContext::derived(
        "test",
        primary.clone(),
        vec![fallback_context.clone()],
        Vec::new(),
    );
    assert!(context.has_fallbacks());
    assert_eq!(context.fallback_ids(), vec!["fallback"]);
    assert_eq!(
        TypeResolver::resolve("fallback_type", Some(&context)),
        Ok(model("Fallback@default"))
    );
    assert_eq!(
        TypeResolver::resolve("primary", Some(&context)),
        Ok(model("Primary@default"))
    );
    // Primary wins when both registries define the name.
    primary.register("fallback_type", model("PrimaryFallback@default"));
    let context = TypeContext::derived("test", primary, vec![fallback_context], Vec::new());
    assert_eq!(
        TypeResolver::resolve("fallback_type", Some(&context)),
        Ok(model("PrimaryFallback@default"))
    );
}

#[test]
fn nested_fallbacks_resolve_deep_types() {
    let mut level2 = TypeRegistry::new();
    level2.register("deep_type", model("Deep@default"));
    let level2 = TypeContext::isolated("level2", level2);
    let level1 = TypeContext::derived("level1", TypeRegistry::new(), vec![level2], Vec::new());
    let root = TypeContext::derived("root", TypeRegistry::new(), vec![level1], Vec::new());
    assert_eq!(
        TypeResolver::resolve("deep_type", Some(&root)),
        Ok(model("Deep@default"))
    );
    // available_type_names only collects direct fallback registries (Ruby).
    assert_eq!(
        TypeResolver::available_type_names(&root),
        Vec::<String>::new()
    );
}

#[test]
fn substitutions_apply_after_resolution_and_are_last_wins() {
    let mut registry = TypeRegistry::new();
    registry.register("my_type", model("From@default"));
    registry.register("other_type", model("Other@default"));
    let substitution = TypeSubstitution::new(model("From@default"), model("To@default"));
    let context = TypeContext::derived(
        "test",
        registry.clone(),
        Vec::new(),
        vec![substitution.clone()],
    );
    assert_eq!(
        TypeResolver::resolve("my_type", Some(&context)),
        Ok(model("To@default"))
    );
    assert_eq!(
        TypeResolver::resolve("other_type", Some(&context)),
        Ok(model("Other@default"))
    );
    assert_eq!(context.substitution_for(&model("From@default")).len(), 1);
    // Substitutions apply to the resolved type and to Class pass-through.
    assert_eq!(
        TypeResolver::resolve_type(&model("From@default"), Some(&context)),
        model("To@default")
    );
    // A later rule for the same source replaces an earlier one (Hash#to_h).
    let context = TypeContext::derived(
        "test",
        registry,
        Vec::new(),
        vec![
            TypeSubstitution::new(model("From@default"), model("First@default")),
            TypeSubstitution::new(model("From@default"), model("Second@default")),
        ],
    );
    assert_eq!(
        TypeResolver::resolve("my_type", Some(&context)),
        Ok(model("Second@default"))
    );
    // The calling context applies its substitutions to a type found in a
    // fallback, not the fallback's own substitutions (Ruby TypeResolver).
    let mut fallback_registry = TypeRegistry::new();
    fallback_registry.register("shared", model("Shared@default"));
    let fallback_context = TypeContext::derived(
        "fallback",
        fallback_registry,
        Vec::new(),
        vec![TypeSubstitution::new(
            model("Shared@default"),
            model("FallbackReplaced@default"),
        )],
    );
    let root = TypeContext::derived(
        "root",
        TypeRegistry::new(),
        vec![fallback_context],
        vec![TypeSubstitution::new(
            model("Shared@default"),
            model("RootReplaced@default"),
        )],
    );
    assert_eq!(
        TypeResolver::resolve("shared", Some(&root)),
        Ok(model("RootReplaced@default"))
    );
}

#[test]
fn contexts_are_immutable_builders_and_equal_by_id() {
    let mut registry = TypeRegistry::new();
    registry.register("custom", model("Custom@default"));
    let context = TypeContext::isolated("test", registry);
    let with_substitution = context.add_substitution(model("Custom@default"), string());
    assert_eq!(context.substitutions().len(), 0);
    assert_eq!(with_substitution.substitutions().len(), 1);
    assert_eq!(with_substitution.id(), "test");
    let default = TypeContext::default_context();
    let with_fallback = context.with_fallbacks(vec![default.clone()]);
    assert!(!context.has_fallbacks());
    assert!(with_fallback.has_fallbacks());
    assert_eq!(with_fallback.fallback_ids(), vec!["default"]);
    // Equality compares ids, matching Ruby TypeContext#==.
    assert_eq!(
        TypeContext::isolated("test", TypeRegistry::new()),
        TypeContext::isolated("test", TypeRegistry::new())
    );
    assert_ne!(
        TypeContext::isolated("test", TypeRegistry::new()),
        TypeContext::isolated("other", TypeRegistry::new())
    );
    // Registry builder replaces existing entries.
    let registry = TypeRegistry::new()
        .with("name", string())
        .with("name", integer());
    assert_eq!(registry.lookup("name"), Some(&integer()));
}
