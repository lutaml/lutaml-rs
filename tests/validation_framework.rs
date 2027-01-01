//! Portable document-level validation framework parity.
//!
//! Expectations come from the Ruby `Lutaml::Model::Validation` specs
//! (`spec/lutaml/model/validation/*_spec.rb`) and the JSON shapes captured
//! from the Ruby baseline (`tests/fixtures/validation_framework/expected.json`);
//! Rust rules and remediations are trait implementations instead of Ruby
//! subclasses.

use lutaml_rs::validation::{
    new_registry, utc_iso8601_from_secs, validate, validate_strict, validate_strict_with_profile,
    validate_with_profile, Context, HasIssues, Issue, LayerResult, Profile, Registry, Remediation,
    RemediationResult, Report, Rule, ValidationError, ValidationFrameworkError, SEVERITIES,
};
use lutaml_rs::value::Value;
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;

fn expected() -> Json {
    serde_json::from_str(include_str!("fixtures/validation_framework/expected.json")).unwrap()
}

fn items_context(items: Json) -> Context {
    Context::with_data([("items", Value::parse_json(&items.to_string()).unwrap())])
}

fn item_count(context: &Context) -> usize {
    match context.value("items") {
        Some(Value::Array(items)) => items.len(),
        _ => 0,
    }
}

struct EmptyItemsRule;
impl Rule for EmptyItemsRule {
    fn code(&self) -> Option<&str> {
        Some("E2E-001")
    }
    fn severity(&self) -> &str {
        "error"
    }
    fn check(&self, context: &Context) -> Vec<Issue> {
        if item_count(context) == 0 {
            vec![self.issue("No items found")]
        } else {
            Vec::new()
        }
    }
}

struct TooManyItemsRule;
impl Rule for TooManyItemsRule {
    fn code(&self) -> Option<&str> {
        Some("E2E-002")
    }
    fn severity(&self) -> &str {
        "warning"
    }
    fn check(&self, context: &Context) -> Vec<Issue> {
        if item_count(context) > 100 {
            vec![self.issue("Too many items")]
        } else {
            Vec::new()
        }
    }
}

struct SkippedRule;
impl Rule for SkippedRule {
    fn code(&self) -> Option<&str> {
        Some("SKIP")
    }
    fn applicable(&self, _context: &Context) -> bool {
        false
    }
    fn check(&self, _context: &Context) -> Vec<Issue> {
        vec![self.issue("should not appear")]
    }
}

struct TestCategoryRule;
impl Rule for TestCategoryRule {
    fn code(&self) -> Option<&str> {
        Some("REG-001")
    }
    fn category(&self) -> &str {
        "test"
    }
}

struct BaseRule;
impl Rule for BaseRule {
    fn code(&self) -> Option<&str> {
        Some("BASE-001")
    }
}

struct ExtraRule;
impl Rule for ExtraRule {
    fn code(&self) -> Option<&str> {
        Some("EXTRA-001")
    }
}

fn rule_codes<'a>(rules: &[&'a dyn Rule]) -> Vec<Option<&'a str>> {
    rules.iter().map(|rule| rule.code()).collect()
}

fn expect_error<T>(result: Result<T, ValidationFrameworkError>) -> ValidationFrameworkError {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error,
    }
}

#[test]
fn validation_runs_registered_rules_and_accumulates_errors() {
    let mut registry = new_registry();
    registry
        .register_named("EmptyItemsRule", EmptyItemsRule)
        .register_named("TooManyItemsRule", TooManyItemsRule);

    let valid = items_context(json!((1..=50).collect::<Vec<_>>()));
    let mut context = valid.clone();
    assert!(validate(&mut context, &registry).is_empty());

    let mut context = items_context(json!([]));
    let issues = validate(&mut context, &registry);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].code.as_deref(), Some("E2E-001"));
    assert!(issues[0].is_error());
    assert_eq!(context.errors(), issues.as_slice());

    let mut context = items_context(json!((1..=101).collect::<Vec<_>>()));
    let issues = validate(&mut context, &registry);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].code.as_deref(), Some("E2E-002"));
    assert!(issues[0].is_warning());

    // Inapplicable rules are skipped.
    registry.register_named("SkippedRule", SkippedRule);
    let mut context = items_context(json!([1]));
    assert!(validate(&mut context, &registry).is_empty());
}

#[test]
fn strict_validation_fails_only_on_error_severity() {
    let mut registry = new_registry();
    registry
        .register_named("EmptyItemsRule", EmptyItemsRule)
        .register_named("TooManyItemsRule", TooManyItemsRule);

    let error = validate_strict(&mut items_context(json!([])), &registry).unwrap_err();
    let ValidationError { message, issues } = &error;
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].code.as_deref(), Some("E2E-001"));
    assert!(message.contains("[E2E-001] No items found"), "{message}");
    assert!(error.to_string().contains("E2E-001"));

    // Warnings and clean runs do not fail.
    assert!(validate_strict(
        &mut items_context(json!((1..=101).collect::<Vec<_>>())),
        &registry
    )
    .is_ok());
    assert!(validate_strict(
        &mut items_context(json!((1..=50).collect::<Vec<_>>())),
        &registry
    )
    .is_ok());
    assert_eq!(new_registry().size(), 0);
}

#[test]
fn issue_wire_shape_matches_ruby_and_validates_severity() {
    assert_eq!(SEVERITIES, &["error", "warning", "info", "notice"]);
    let fixture = expected();
    let full = Issue::new(Some("error"), Some("TEST-001"), Some("Something is wrong"))
        .unwrap()
        .with_location("file.xml")
        .with_line(42)
        .with_suggestion("Fix it");
    assert_eq!(serde_json::to_value(&full).unwrap(), fixture["issue_full"]);
    let round: Issue = serde_json::from_value(fixture["issue_full"].clone()).unwrap();
    assert_eq!(round, full);

    let minimal = Issue::new(Some("warning"), Some("W"), Some("m")).unwrap();
    assert_eq!(
        serde_json::to_value(&minimal).unwrap(),
        fixture["issue_minimal"]
    );
    let nil_severity = Issue::new(None, Some("T"), Some("m")).unwrap();
    assert_eq!(
        serde_json::to_value(&nil_severity).unwrap(),
        fixture["issue_nil_severity"]
    );
    let null_line: Issue =
        serde_json::from_value(json!({"severity":"info","code":"I","message":"m","line":null}))
            .unwrap();
    assert_eq!(
        serde_json::to_value(&null_line).unwrap(),
        fixture["issue_null_line"]
    );

    for severity in SEVERITIES {
        assert!(Issue::new(Some(severity), Some("T"), Some("m")).is_ok());
    }
    let error = Issue::new(Some("critical"), Some("T"), Some("m")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Invalid severity: critical. Must be one of: error, warning, info, notice"
    );
    // Deserializing an invalid severity is rejected just like Ruby's constructor.
    assert!(serde_json::from_value::<Issue>(json!({"severity":"critical","code":"T"})).is_err());

    assert!(full.is_error() && !full.is_warning() && !full.is_info() && !full.is_notice());
    assert!(minimal.is_warning() && !minimal.is_error());
}

#[test]
fn layer_report_and_remediation_result_wire_shapes_match_ruby() {
    let fixture = expected();
    let issue = Issue::new(Some("error"), Some("TEST-001"), Some("Something is wrong"))
        .unwrap()
        .with_location("file.xml")
        .with_line(42)
        .with_suggestion("Fix it");
    let layer = LayerResult::new("Structure", "fail")
        .with_duration_ms(15)
        .with_issues(vec![issue.clone()]);
    assert_eq!(serde_json::to_value(&layer).unwrap(), fixture["layer"]);
    assert!(layer.is_fail() && !layer.is_pass());
    let empty = LayerResult::new("x", "pass");
    assert_eq!(
        serde_json::to_value(&empty).unwrap(),
        fixture["layer_empty"]
    );
    assert!(empty.is_pass());
    assert_eq!(layer.errors().len(), 1);
    assert_eq!(layer.errors()[0].code.as_deref(), Some("TEST-001"));
    assert!(layer.warnings().is_empty());

    let report = Report::new(Some("test.xml"), Some(true))
        .with_timestamp("2026-01-02T03:04:05Z")
        .with_duration_ms(50)
        .with_layers(vec![layer.clone()]);
    assert_eq!(
        serde_json::to_value(&report).unwrap(),
        fixture["report_fixed_timestamp"]
    );
    assert_eq!(report.issues().len(), 1);
    assert_eq!(report.errors().len(), 1);
    assert!(report.warnings().is_empty());
    let round: Report = serde_json::from_value(fixture["report_fixed_timestamp"].clone()).unwrap();
    assert_eq!(round, report);

    let empty_report = Report::new(Some("empty.xml"), Some(true));
    assert!(empty_report.issues().is_empty());
    assert!(empty_report.errors().is_empty());
    let timestamp = empty_report.timestamp.as_deref().unwrap();
    assert_eq!(timestamp.len(), 20, "{timestamp}");
    assert!(timestamp.ends_with('Z'), "{timestamp}");
    assert!(timestamp.as_bytes()[4] == b'-' && timestamp.as_bytes()[10] == b'T');

    let remediation = RemediationResult::new(true, Some("Fixed"))
        .with_fixed_codes(vec!["DOC-020".into(), "DOC-030".into()]);
    assert_eq!(
        serde_json::to_value(&remediation).unwrap(),
        fixture["remediation"]
    );
    let no_codes = RemediationResult::new(false, Some("nope"));
    assert_eq!(
        serde_json::to_value(&no_codes).unwrap(),
        fixture["remediation_no_codes"]
    );
    assert!(no_codes.fixed_codes.is_none());
}

#[test]
fn utc_timestamp_formatting_matches_ruby_iso8601() {
    assert_eq!(utc_iso8601_from_secs(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc_iso8601_from_secs(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(utc_iso8601_from_secs(1_577_836_800), "2020-01-01T00:00:00Z");
    assert_eq!(utc_iso8601_from_secs(86_399), "1970-01-01T23:59:59Z");
}

#[test]
fn registry_lookup_registration_and_reset_match_ruby() {
    let mut registry = Registry::new();
    registry.register_named("TestCategoryRule", TestCategoryRule);
    assert_eq!(registry.size(), 1);
    assert_eq!(registry.all().len(), 1);
    assert_eq!(registry.all()[0].code(), Some("REG-001"));

    // Duplicate registration is ignored; new rules invalidate the cached list.
    registry.register_named("TestCategoryRule", TestCategoryRule);
    assert_eq!(registry.size(), 1);
    registry.register_named("BaseRule", BaseRule);
    assert_eq!(registry.all().len(), 2);

    assert_eq!(registry.for_category("test").len(), 1);
    assert!(registry.for_category("other").is_empty());
    assert_eq!(registry.find("REG-001").unwrap().code(), Some("REG-001"));
    assert!(registry.find("UNKNOWN").is_none());

    let mut classes = registry.rule_classes();
    classes.push("added".into());
    assert_eq!(registry.rule_classes().len(), 2);
    assert!(registry
        .rule_classes()
        .iter()
        .any(|name| name == "TestCategoryRule"));

    registry.reset();
    assert_eq!(registry.size(), 0);
    assert!(registry.all().is_empty());
}

#[test]
fn profiles_load_yaml_resolve_imports_and_detect_cycles() {
    let profile = Profile::new("basic")
        .with_description("Basic checks")
        .with_rule_names(["TestRule"]);
    assert_eq!(profile.name, "basic");
    assert_eq!(profile.description.as_deref(), Some("Basic checks"));
    assert_eq!(profile.rule_names, vec!["TestRule"]);
    assert!(profile.imports.is_empty());
    let registry = new_registry();
    assert!(profile
        .resolve(&registry, &BTreeMap::new())
        .unwrap()
        .is_empty());

    // File loading uses the same YAML shape (`name`, `description`, `rules`, `import`).
    let dir = std::env::temp_dir().join(format!("lutaml-validation-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let good = dir.join("basic.yml");
    std::fs::write(
        &good,
        "name: loaded\ndescription: Loaded profile\nrules:\n- RuleA\n- RuleB\nimport:\n- base\n",
    )
    .unwrap();
    let loaded = Profile::load(&good).unwrap();
    assert_eq!(loaded.name, "loaded");
    assert_eq!(loaded.rule_names, vec!["RuleA", "RuleB"]);
    assert_eq!(loaded.imports, vec!["base"]);

    let missing = dir.join("bad.yml");
    std::fs::write(&missing, "description: no name\n").unwrap();
    let error = Profile::load(&missing).unwrap_err();
    assert!(matches!(error, ValidationFrameworkError::InvalidProfile(_)));
    assert!(error
        .to_string()
        .contains("must contain a 'name' string key"));
    let array = dir.join("array.yml");
    std::fs::write(&array, "- just\n- an\n- array\n").unwrap();
    assert!(matches!(
        Profile::load(&array).unwrap_err(),
        ValidationFrameworkError::InvalidProfile(_)
    ));
    let _ = std::fs::remove_file(&good);
    let _ = std::fs::remove_file(&missing);
    let _ = std::fs::remove_file(&array);
    let _ = std::fs::remove_dir(&dir);

    // Imports resolve before the profile's own rules.
    let mut registry = Registry::new();
    registry
        .register_named("BaseRule", BaseRule)
        .register_named("ExtraRule", ExtraRule);
    let base = Profile::new("base").with_rule_names(["BaseRule"]);
    let extended = Profile::new("extended")
        .with_rule_names(["ExtraRule"])
        .with_imports(["base"]);
    let profiles = BTreeMap::from([("base".into(), base), ("extended".into(), extended.clone())]);
    let rules = extended.resolve(&registry, &profiles).unwrap();
    assert_eq!(
        rule_codes(&rules),
        vec![Some("BASE-001"), Some("EXTRA-001")]
    );

    // Missing imports are ignored.
    let orphan = Profile::new("orphan")
        .with_rule_names(["ExtraRule"])
        .with_imports(["nonexistent"]);
    assert_eq!(
        rule_codes(&orphan.resolve(&registry, &BTreeMap::new()).unwrap()),
        vec![Some("EXTRA-001")]
    );

    // Circular imports, direct and deep.
    let a = Profile::new("a").with_imports(["b"]);
    let b = Profile::new("b").with_imports(["a"]);
    let cycle = BTreeMap::from([("a".into(), a.clone()), ("b".into(), b)]);
    let error = expect_error(a.resolve(&registry, &cycle));
    assert!(matches!(
        error,
        ValidationFrameworkError::CircularProfileImport(_)
    ));
    assert_eq!(error.to_string(), "Circular profile import detected: a");

    let a = Profile::new("a").with_imports(["b"]);
    let b = Profile::new("b").with_imports(["c"]);
    let c = Profile::new("c").with_imports(["a"]);
    let deep = BTreeMap::from([("a".into(), a.clone()), ("b".into(), b), ("c".into(), c)]);
    assert!(matches!(
        expect_error(a.resolve(&registry, &deep)),
        ValidationFrameworkError::CircularProfileImport(_)
    ));
}

#[test]
fn validation_with_profile_runs_only_selected_rules() {
    let mut registry = Registry::new();
    registry
        .register_named("EmptyItemsRule", EmptyItemsRule)
        .register_named("BaseRule", BaseRule);
    let base = Profile::new("base").with_rule_names(["EmptyItemsRule"]);
    let profiles = BTreeMap::from([("base".into(), base.clone())]);

    let mut context = items_context(json!([]));
    let issues = validate_with_profile(&mut context, &registry, &base, &profiles).unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].code.as_deref(), Some("E2E-001"));
    let error =
        validate_strict_with_profile(&mut items_context(json!([])), &registry, &base, &profiles)
            .unwrap_err();
    assert_eq!(error.issues.len(), 1);
}

#[test]
fn rule_defaults_match_ruby_base_class() {
    struct DefaultRule;
    impl Rule for DefaultRule {}

    let rule = DefaultRule;
    assert_eq!(rule.code(), None);
    assert_eq!(rule.category(), "general");
    assert_eq!(rule.severity(), "error");
    let context = Context::new();
    assert!(rule.applicable(&context));
    assert!(rule.check(&context).is_empty());
    assert!(!rule.needs_deferred());
    rule.collect(&Value::Null, &context);
    assert!(rule.complete(&context).is_empty());
    let issue = rule.issue("broken");
    assert!(issue.is_error());
    assert_eq!(issue.code, None);
    assert_eq!(issue.message.as_deref(), Some("broken"));
}

struct FixDoc020;
impl Remediation for FixDoc020 {
    fn id(&self) -> Option<&str> {
        Some("REM-001")
    }
    fn targets(&self) -> Option<Vec<String>> {
        Some(vec!["DOC-020".into()])
    }
    fn applicable(&self, _context: &Context, issues: &[Issue]) -> bool {
        issues
            .iter()
            .any(|issue| issue.code.as_deref() == Some("DOC-020"))
    }
    fn fix(
        &self,
        _context: &mut Context,
        _issues: &[Issue],
    ) -> Result<RemediationResult, ValidationFrameworkError> {
        Ok(RemediationResult::new(true, Some("Fixed DOC-020"))
            .with_fixed_codes(vec!["DOC-020".into()]))
    }
}

#[test]
fn remediation_defaults_and_subclass_behavior_match_ruby() {
    struct BaseRemediation;
    impl Remediation for BaseRemediation {}

    let base = BaseRemediation;
    assert_eq!(base.id(), None);
    assert_eq!(base.targets(), None);
    let mut context = Context::new();
    assert!(base.applicable(&context, &[]));
    let error = base.fix(&mut context, &[]).unwrap_err();
    assert!(matches!(error, ValidationFrameworkError::NotImplemented(_)));
    assert!(error.to_string().contains("must be implemented"));
    assert!(base.preview(&context, &[]).is_none());

    let remediation = FixDoc020;
    assert_eq!(remediation.id(), Some("REM-001"));
    assert_eq!(remediation.targets(), Some(vec!["DOC-020".into()]));
    let issue = Issue::new(Some("error"), Some("DOC-020"), Some("bad")).unwrap();
    assert!(remediation.applicable(&context, std::slice::from_ref(&issue)));
    assert!(!remediation.applicable(&context, &[]));
    let result = remediation.fix(&mut context, &[issue]).unwrap();
    assert_eq!(result.success, Some(true));
    assert_eq!(result.fixed_codes, Some(vec!["DOC-020".into()]));
}

#[test]
fn context_accumulates_errors_state_and_resets() {
    let mut context = Context::new();
    assert!(context.errors().is_empty());
    let issue = Issue::new(Some("error"), Some("T-001"), Some("bad")).unwrap();
    context.add_error(issue.clone());
    assert_eq!(context.errors().len(), 1);
    assert_eq!(context.errors()[0], issue);
    context.add_errors([
        Issue::new(Some("error"), Some("T-0"), Some("bad 0")).unwrap(),
        Issue::new(Some("error"), Some("T-1"), Some("bad 1")).unwrap(),
    ]);
    assert_eq!(context.errors().len(), 3);
    context
        .rule_state("R-001")
        .insert("count".into(), Value::parse_json("5").unwrap());
    assert_eq!(
        context.rule_state("R-001").get("count"),
        Some(&Value::parse_json("5").unwrap())
    );
    context
        .rule_state("R-001")
        .insert("val".into(), Value::parse_json("\"a\"").unwrap());
    context
        .rule_state("R-002")
        .insert("val".into(), Value::parse_json("\"b\"").unwrap());
    let first = context.rule_state("R-001").get("val").cloned();
    let second = context.rule_state("R-002").get("val").cloned();
    assert_ne!(first, second);
    context.reset();
    assert!(context.errors().is_empty());
    assert!(context.rule_state("R-001").is_empty());
}

struct OverrideRule;
impl Rule for OverrideRule {
    fn code(&self) -> Option<&str> {
        Some("OVR-001")
    }
    fn check(&self, _context: &Context) -> Vec<Issue> {
        vec![self
            .issue_with("overridden", Some("info"), Some("OTHER"))
            .with_location("file.xml")
            .with_line(7)
            .with_suggestion("Fix it")]
    }
}

#[test]
fn rule_issue_helper_overrides_match_ruby_keywords() {
    let rule = OverrideRule;
    let issues = rule.check(&Context::new());
    assert_eq!(issues.len(), 1);
    let issue = &issues[0];
    assert_eq!(issue.severity.as_deref(), Some("info"));
    assert_eq!(issue.code.as_deref(), Some("OTHER"));
    assert_eq!(issue.message.as_deref(), Some("overridden"));
    assert_eq!(issue.location.as_deref(), Some("file.xml"));
    assert_eq!(issue.line, Some(7));
    assert_eq!(issue.suggestion.as_deref(), Some("Fix it"));
    assert!(!issue.is_error() && issue.is_info());

    // The builder methods also override severity/code on a plain issue.
    let direct = Issue::error(Some("A"), "msg")
        .with_severity("warning")
        .with_code("B");
    assert_eq!(direct.severity.as_deref(), Some("warning"));
    assert_eq!(direct.code.as_deref(), Some("B"));
    assert!(direct.is_warning());
}

#[test]
fn registry_auto_discover_is_a_named_host_only_boundary() {
    let mut registry = new_registry();
    let error = registry.auto_discover(std::env::temp_dir()).unwrap_err();
    assert!(matches!(error, ValidationFrameworkError::HostOnly(_)));
    assert!(error
        .to_string()
        .contains("Registry.auto_discover requires Ruby rule files"));
    assert_eq!(registry.size(), 0);
}

#[test]
fn strict_validation_aggregates_error_messages_in_rule_order() {
    struct FirstError;
    impl Rule for FirstError {
        fn code(&self) -> Option<&str> {
            Some("E-001")
        }
        fn check(&self, _context: &Context) -> Vec<Issue> {
            vec![self.issue("first")]
        }
    }
    struct WarningOnly;
    impl Rule for WarningOnly {
        fn code(&self) -> Option<&str> {
            Some("W-001")
        }
        fn severity(&self) -> &str {
            "warning"
        }
        fn check(&self, _context: &Context) -> Vec<Issue> {
            vec![self.issue("warning only")]
        }
    }
    struct SecondError;
    impl Rule for SecondError {
        fn code(&self) -> Option<&str> {
            Some("E-002")
        }
        fn check(&self, _context: &Context) -> Vec<Issue> {
            vec![self.issue("second")]
        }
    }
    let mut registry = new_registry();
    registry
        .register_named("FirstError", FirstError)
        .register_named("WarningOnly", WarningOnly)
        .register_named("SecondError", SecondError);
    let error = validate_strict(&mut Context::new(), &registry).unwrap_err();
    assert_eq!(error.issues.len(), 2);
    assert_eq!(error.issues[0].code.as_deref(), Some("E-001"));
    assert_eq!(error.issues[1].code.as_deref(), Some("E-002"));
    assert_eq!(error.message, "[E-001] first\n[E-002] second");
}
