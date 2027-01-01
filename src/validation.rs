//! Portable document-level validation framework.
//!
//! Ports Ruby `Lutaml::Model::Validation` (issue, layer result, report,
//! context, registry, YAML profile, rule and remediation abstractions). Ruby
//! expresses domain rules and remediations as subclasses; the portable surface
//! uses the [`Rule`] and [`Remediation`] traits with the same default
//! behavior, issue aggregation and JSON member names as the Ruby baseline.

use crate::value::Value;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Allowed severity levels for a validation [`Issue`].
pub const SEVERITIES: &[&str] = &["error", "warning", "info", "notice"];

/// Failure of the validation framework itself (not a model validation issue).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationFrameworkError {
    /// An issue was constructed with an unknown severity.
    InvalidSeverity(String),
    /// A profile YAML document is not an object with a string `name`.
    InvalidProfile(String),
    /// Profile imports form a cycle.
    CircularProfileImport(String),
    /// A remediation trait method was not overridden.
    NotImplemented(String),
    /// A profile could not be read or parsed.
    ProfileIo(String),
    /// A Ruby-host-only mechanism was invoked from the portable runtime.
    HostOnly(String),
}

impl fmt::Display for ValidationFrameworkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSeverity(severity) => write!(
                f,
                "Invalid severity: {severity}. Must be one of: {}",
                SEVERITIES.join(", ")
            ),
            Self::InvalidProfile(path) => {
                write!(f, "Profile YAML must contain a 'name' string key: {path}")
            }
            Self::CircularProfileImport(name) => {
                write!(f, "Circular profile import detected: {name}")
            }
            Self::NotImplemented(detail) => f.write_str(detail),
            Self::ProfileIo(detail) => f.write_str(detail),
            Self::HostOnly(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for ValidationFrameworkError {}

/// One validation finding: severity, code, message and optional location data.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Issue {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Deserialize)]
struct IssueWire {
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    line: Option<i64>,
    #[serde(default)]
    suggestion: Option<String>,
}

impl<'de> Deserialize<'de> for Issue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = IssueWire::deserialize(deserializer)?;
        let issue = Self {
            severity: wire.severity,
            code: wire.code,
            message: wire.message,
            location: wire.location,
            line: wire.line,
            suggestion: wire.suggestion,
        };
        issue
            .validate_severity()
            .map_err(serde::de::Error::custom)?;
        Ok(issue)
    }
}

impl Issue {
    /// Build an issue from the required members. `severity` must be `None` or
    /// one of [`SEVERITIES`]; it is validated exactly as Ruby's constructor
    /// does.
    pub fn new(
        severity: Option<&str>,
        code: Option<&str>,
        message: Option<&str>,
    ) -> Result<Self, ValidationFrameworkError> {
        let issue = Self {
            severity: severity.map(str::to_owned),
            code: code.map(str::to_owned),
            message: message.map(str::to_owned),
            location: None,
            line: None,
            suggestion: None,
        };
        issue.validate_severity()?;
        Ok(issue)
    }

    /// The default error issue a rule builds through its `issue` helper.
    pub fn error(code: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            severity: Some("error".to_owned()),
            code: code.map(str::to_owned),
            message: Some(message.into()),
            location: None,
            line: None,
            suggestion: None,
        }
    }

    pub fn with_location(mut self, location: impl Into<String>) -> Self {
        self.location = Some(location.into());
        self
    }

    pub fn with_line(mut self, line: i64) -> Self {
        self.line = Some(line);
        self
    }

    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    /// Override the severity (Rule#issue `severity:` keyword).
    pub fn with_severity(mut self, severity: impl Into<String>) -> Self {
        self.severity = Some(severity.into());
        self
    }

    /// Override the code (Rule#issue `code:` keyword).
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    pub fn validate_severity(&self) -> Result<(), ValidationFrameworkError> {
        match &self.severity {
            Some(severity) if !SEVERITIES.contains(&severity.as_str()) => {
                Err(ValidationFrameworkError::InvalidSeverity(severity.clone()))
            }
            _ => Ok(()),
        }
    }

    pub fn is_error(&self) -> bool {
        self.severity.as_deref() == Some("error")
    }

    pub fn is_warning(&self) -> bool {
        self.severity.as_deref() == Some("warning")
    }

    pub fn is_info(&self) -> bool {
        self.severity.as_deref() == Some("info")
    }

    pub fn is_notice(&self) -> bool {
        self.severity.as_deref() == Some("notice")
    }
}

/// Shared severity filtering for objects that expose an issue collection.
pub trait HasIssues {
    fn issues(&self) -> Vec<&Issue>;

    fn errors(&self) -> Vec<&Issue> {
        self.issues().into_iter().filter(|i| i.is_error()).collect()
    }

    fn warnings(&self) -> Vec<&Issue> {
        self.issues()
            .into_iter()
            .filter(|i| i.is_warning())
            .collect()
    }

    fn infos(&self) -> Vec<&Issue> {
        self.issues().into_iter().filter(|i| i.is_info()).collect()
    }

    fn notices(&self) -> Vec<&Issue> {
        self.issues()
            .into_iter()
            .filter(|i| i.is_notice())
            .collect()
    }
}

/// Result of one validation layer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issues: Option<Vec<Issue>>,
}

impl LayerResult {
    pub fn new(name: impl Into<String>, status: impl Into<String>) -> Self {
        Self {
            name: Some(name.into()),
            status: Some(status.into()),
            duration_ms: None,
            issues: None,
        }
    }

    pub fn with_duration_ms(mut self, duration_ms: i64) -> Self {
        self.duration_ms = Some(duration_ms);
        self
    }

    pub fn with_issues(mut self, issues: Vec<Issue>) -> Self {
        self.issues = Some(issues);
        self
    }

    pub fn is_pass(&self) -> bool {
        self.status.as_deref() == Some("pass")
    }

    pub fn is_fail(&self) -> bool {
        self.status.as_deref() == Some("fail")
    }
}

impl HasIssues for LayerResult {
    fn issues(&self) -> Vec<&Issue> {
        self.issues
            .as_ref()
            .map(|issues| issues.iter().collect())
            .unwrap_or_default()
    }
}

/// Result of a remediation fix attempt.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemediationResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub success: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed_codes: Option<Vec<String>>,
}

impl RemediationResult {
    pub fn new(success: bool, message: Option<&str>) -> Self {
        Self {
            success: Some(success),
            message: message.map(str::to_owned),
            fixed_codes: None,
        }
    }

    pub fn with_fixed_codes(mut self, fixed_codes: Vec<String>) -> Self {
        self.fixed_codes = Some(fixed_codes);
        self
    }
}

/// One validation report: source metadata and the per-layer results.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<LayerResult>>,
}

impl Report {
    /// Build a report; the timestamp defaults to the current UTC time in Ruby's
    /// `Time#iso8601` spelling, as Ruby's constructor does.
    pub fn new(source: Option<&str>, valid: Option<bool>) -> Self {
        Self {
            source: source.map(str::to_owned),
            timestamp: Some(utc_iso8601_now()),
            valid,
            duration_ms: None,
            layers: None,
        }
    }

    pub fn with_timestamp(mut self, timestamp: impl Into<String>) -> Self {
        self.timestamp = Some(timestamp.into());
        self
    }

    pub fn with_duration_ms(mut self, duration_ms: i64) -> Self {
        self.duration_ms = Some(duration_ms);
        self
    }

    pub fn with_layers(mut self, layers: Vec<LayerResult>) -> Self {
        self.layers = Some(layers);
        self
    }
}

impl HasIssues for Report {
    fn issues(&self) -> Vec<&Issue> {
        self.layers
            .as_ref()
            .map(|layers| layers.iter().flat_map(HasIssues::issues).collect())
            .unwrap_or_default()
    }
}

/// UTC ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SSZ`) from Unix seconds.
pub fn utc_iso8601_from_secs(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rem = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

fn utc_iso8601_now() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    utc_iso8601_from_secs(seconds)
}

/// Days since 1970-01-01 to a proleptic Gregorian calendar date.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Mutable validation context: accumulated issues, per-rule state and the
/// document data rules inspect (Ruby's `context[:member]`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    errors: Vec<Issue>,
    rule_state: BTreeMap<String, BTreeMap<String, Value>>,
    data: BTreeMap<String, Value>,
}

impl Context {
    pub fn new() -> Self {
        Self::default()
    }

    /// A context carrying document data for rules to inspect.
    pub fn with_data<I, K>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, Value)>,
        K: Into<String>,
    {
        let mut context = Self::default();
        for (key, value) in pairs {
            context.data.insert(key.into(), value);
        }
        context
    }

    pub fn set_value(&mut self, key: impl Into<String>, value: impl Into<Value>) -> &mut Self {
        self.data.insert(key.into(), value.into());
        self
    }

    /// Read a data member; absent members are `None` (Ruby's `context[:x]`).
    pub fn value(&self, key: &str) -> Option<&Value> {
        self.data.get(key)
    }

    pub fn errors(&self) -> &[Issue] {
        &self.errors
    }

    pub fn add_error(&mut self, issue: Issue) {
        self.errors.push(issue);
    }

    pub fn add_errors(&mut self, issues: impl IntoIterator<Item = Issue>) {
        self.errors.extend(issues);
    }

    /// Per-rule scratch state, created on first access.
    pub fn rule_state(&mut self, rule_code: &str) -> &mut BTreeMap<String, Value> {
        self.rule_state.entry(rule_code.to_owned()).or_default()
    }

    pub fn reset(&mut self) {
        self.errors.clear();
        self.rule_state.clear();
    }
}

/// A validation rule. The defaults mirror Ruby's `Validation::Rule` base
/// class: no code, category `general`, severity `error`, applicable to every
/// context, no issues, not deferred.
pub trait Rule {
    fn code(&self) -> Option<&str> {
        None
    }

    fn category(&self) -> &str {
        "general"
    }

    fn severity(&self) -> &str {
        "error"
    }

    fn applicable(&self, _context: &Context) -> bool {
        true
    }

    fn check(&self, _context: &Context) -> Vec<Issue> {
        Vec::new()
    }

    fn needs_deferred(&self) -> bool {
        false
    }

    fn collect(&self, _element: &Value, _context: &Context) {}

    fn complete(&self, _context: &Context) -> Vec<Issue> {
        Vec::new()
    }

    /// Build an issue inheriting this rule's severity and code.
    fn issue(&self, message: &str) -> Issue {
        Issue {
            severity: Some(self.severity().to_owned()),
            code: self.code().map(str::to_owned),
            message: Some(message.to_owned()),
            location: None,
            line: None,
            suggestion: None,
        }
    }

    /// Build an issue overriding severity and/or code, as Ruby's `issue`
    /// helper accepts `severity:` and `code:` keywords.
    /// `with_location`/`with_line`/`with_suggestion` supply the remaining
    /// Ruby keywords.
    fn issue_with(&self, message: &str, severity: Option<&str>, code: Option<&str>) -> Issue {
        Issue {
            severity: Some(severity.unwrap_or(self.severity()).to_owned()),
            code: Some(code.unwrap_or_else(|| self.code().unwrap_or("")).to_owned())
                .filter(|value| !value.is_empty()),
            message: Some(message.to_owned()),
            location: None,
            line: None,
            suggestion: None,
        }
    }
}

struct RuleEntry {
    name: String,
    rule: Box<dyn Rule>,
}

/// Instance-based rule registry: register rule values, look them up by code,
/// category or declared name, and list them for validation runs.
#[derive(Default)]
pub struct Registry {
    entries: Vec<RuleEntry>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a rule value under its Rust type name. Registering the same
    /// name twice is a no-op, matching Ruby's class registry.
    pub fn register<R: Rule + 'static>(&mut self, rule: R) -> &mut Self {
        self.register_named(std::any::type_name::<R>(), rule)
    }

    /// Register a rule under an explicit name (Ruby's class name).
    pub fn register_named<R: Rule + 'static>(
        &mut self,
        name: impl Into<String>,
        rule: R,
    ) -> &mut Self {
        let name = name.into();
        if !self.entries.iter().any(|entry| entry.name == name) {
            self.entries.push(RuleEntry {
                name,
                rule: Box::new(rule),
            });
        }
        self
    }

    /// Ruby `Registry#auto_discover` loads and requires Ruby rule files
    /// (`**/*_rule.rb`). The portable runtime has no Ruby file loader: rules
    /// are Rust trait implementations registered directly.
    pub fn auto_discover(
        &mut self,
        _directory: impl AsRef<std::path::Path>,
    ) -> Result<(), ValidationFrameworkError> {
        Err(ValidationFrameworkError::HostOnly(
            "Registry.auto_discover requires Ruby rule files and is Ruby-host-only; \
             register Rule implementations directly"
                .to_owned(),
        ))
    }

    pub fn all(&self) -> Vec<&dyn Rule> {
        self.entries
            .iter()
            .map(|entry| entry.rule.as_ref())
            .collect()
    }

    pub fn for_category(&self, category: &str) -> Vec<&dyn Rule> {
        self.all()
            .into_iter()
            .filter(|rule| rule.category() == category)
            .collect()
    }

    pub fn find(&self, code: &str) -> Option<&dyn Rule> {
        self.all()
            .into_iter()
            .find(|rule| rule.code() == Some(code))
    }

    /// Look up a rule by its registered name (Ruby profile `rules:` entries).
    pub fn find_by_name(&self, name: &str) -> Option<&dyn Rule> {
        self.entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.rule.as_ref())
    }

    pub fn reset(&mut self) {
        self.entries.clear();
    }

    /// Registered rule names, returned as a defensive copy.
    pub fn rule_classes(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    pub fn size(&self) -> usize {
        self.entries.len()
    }
}

/// A composable validation profile loaded from YAML. Selects which registered
/// rules run; profiles can import other profiles for reuse across levels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, alias = "rules")]
    pub rule_names: Vec<String>,
    #[serde(default, alias = "import")]
    pub imports: Vec<String>,
}

impl Profile {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            rule_names: Vec::new(),
            imports: Vec::new(),
        }
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn with_rule_names<I, S>(mut self, rule_names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.rule_names = rule_names.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_imports<I, S>(mut self, imports: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.imports = imports.into_iter().map(Into::into).collect();
        self
    }

    /// Parse a profile from YAML text. The document must be a mapping with a
    /// string `name`; `description`, `rules` and `import` are optional.
    #[cfg(feature = "generator")]
    pub fn from_yaml(text: &str, source: &str) -> Result<Self, ValidationFrameworkError> {
        let value: serde_json::Value = serde_yaml::from_str(text)
            .map_err(|_error| ValidationFrameworkError::InvalidProfile(source.to_owned()))?;
        Self::from_yaml_value(&value, source)
    }

    #[cfg(feature = "generator")]
    fn from_yaml_value(
        value: &serde_json::Value,
        source: &str,
    ) -> Result<Self, ValidationFrameworkError> {
        let invalid = || ValidationFrameworkError::InvalidProfile(source.to_owned());
        let map = value.as_object().ok_or_else(invalid)?;
        let name = map
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(invalid)?;
        let description = map
            .get("description")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let names = |key: &str| -> Vec<String> {
            map.get(key)
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        Ok(Self {
            name: name.to_owned(),
            description,
            rule_names: names("rules"),
            imports: names("import"),
        })
    }

    /// Load a profile from a YAML file.
    #[cfg(feature = "generator")]
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self, ValidationFrameworkError> {
        let path = path.as_ref();
        let source = path.display().to_string();
        let text = std::fs::read_to_string(path)
            .map_err(|error| ValidationFrameworkError::ProfileIo(error.to_string()))?;
        Self::from_yaml(&text, &source)
    }

    /// Resolve this profile against a registry: imported profiles first (in
    /// declaration order), then this profile's own rules. Unknown imports and
    /// unknown rule names are skipped; circular imports are an error.
    pub fn resolve<'a>(
        &self,
        registry: &'a Registry,
        profiles: &BTreeMap<String, Profile>,
    ) -> Result<Vec<&'a dyn Rule>, ValidationFrameworkError> {
        let visited = BTreeSet::new();
        self.resolve_with(registry, profiles, &visited)
    }

    fn resolve_with<'a>(
        &self,
        registry: &'a Registry,
        profiles: &BTreeMap<String, Profile>,
        visited: &BTreeSet<String>,
    ) -> Result<Vec<&'a dyn Rule>, ValidationFrameworkError> {
        if visited.contains(&self.name) {
            return Err(ValidationFrameworkError::CircularProfileImport(
                self.name.clone(),
            ));
        }
        let mut next = visited.clone();
        next.insert(self.name.clone());
        let mut resolved: Vec<&dyn Rule> = Vec::new();
        for import in &self.imports {
            let Some(imported) = profiles.get(import) else {
                continue;
            };
            for rule in imported.resolve_with(registry, profiles, &next)? {
                if !resolved.iter().any(|seen| std::ptr::eq(*seen, rule)) {
                    resolved.push(rule);
                }
            }
        }
        for name in &self.rule_names {
            if let Some(rule) = registry.find_by_name(name) {
                if !resolved.iter().any(|seen| std::ptr::eq(*seen, rule)) {
                    resolved.push(rule);
                }
            }
        }
        Ok(resolved)
    }
}

/// A remediation for a family of issue codes. The defaults mirror Ruby's
/// `Validation::Remediation` base class; the base fix is not implemented.
pub trait Remediation {
    fn id(&self) -> Option<&str> {
        None
    }

    fn targets(&self) -> Option<Vec<String>> {
        None
    }

    fn applicable(&self, _context: &Context, _issues: &[Issue]) -> bool {
        true
    }

    fn fix(
        &self,
        _context: &mut Context,
        _issues: &[Issue],
    ) -> Result<RemediationResult, ValidationFrameworkError> {
        Err(ValidationFrameworkError::NotImplemented(
            "Remediation#fix must be implemented by subclass".to_owned(),
        ))
    }

    fn preview(&self, _context: &Context, _issues: &[Issue]) -> Option<RemediationResult> {
        None
    }
}

/// The error raised by strict validation when at least one error-severity
/// issue is reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationError {
    pub message: String,
    pub issues: Vec<Issue>,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ValidationError {}

/// A fresh, empty rule registry (Ruby `Validation.new_registry`).
pub fn new_registry() -> Registry {
    Registry::new()
}

fn run_rules(context: &mut Context, rules: &[&dyn Rule]) -> Vec<Issue> {
    let mut all_issues = Vec::new();
    for rule in rules {
        if !rule.applicable(context) {
            continue;
        }
        let issues = rule.check(context);
        context.add_errors(issues.iter().cloned());
        all_issues.extend(issues);
    }
    all_issues
}

/// Run every registered rule against `context`, accumulating issues on the
/// context and returning them in rule order.
pub fn validate(context: &mut Context, registry: &Registry) -> Vec<Issue> {
    run_rules(context, &registry.all())
}

/// Run the rules selected by `profile` against `context`.
pub fn validate_with_profile(
    context: &mut Context,
    registry: &Registry,
    profile: &Profile,
    profiles: &BTreeMap<String, Profile>,
) -> Result<Vec<Issue>, ValidationFrameworkError> {
    let rules = profile.resolve(registry, profiles)?;
    Ok(run_rules(context, &rules))
}

fn strict_result(issues: Vec<Issue>) -> Result<(), ValidationError> {
    let errors: Vec<Issue> = issues.into_iter().filter(Issue::is_error).collect();
    if errors.is_empty() {
        return Ok(());
    }
    let message = errors
        .iter()
        .map(|issue| {
            format!(
                "[{}] {}",
                issue.code.as_deref().unwrap_or(""),
                issue.message.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Err(ValidationError {
        message,
        issues: errors,
    })
}

/// Run every registered rule and fail on error-severity issues; warnings and
/// lower severities do not fail.
pub fn validate_strict(context: &mut Context, registry: &Registry) -> Result<(), ValidationError> {
    let issues = validate(context, registry);
    strict_result(issues)
}

/// Run the rules selected by `profile` and fail on error-severity issues.
pub fn validate_strict_with_profile(
    context: &mut Context,
    registry: &Registry,
    profile: &Profile,
    profiles: &BTreeMap<String, Profile>,
) -> Result<(), ValidationError> {
    let issues = validate_with_profile(context, registry, profile, profiles).map_err(|error| {
        ValidationError {
            message: error.to_string(),
            issues: Vec::new(),
        }
    })?;
    strict_result(issues)
}
