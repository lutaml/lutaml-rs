//! Portable type resolution: registries, contexts, substitutions and the
//! ordered fallback chain of Ruby's `Lutaml::Model::TypeResolver`.
//!
//! Ruby resolves type names against live `TypeRegistry` objects that map
//! symbols to Ruby classes and applies `TypeSubstitution` objects keyed by
//! class identity. The portable counterpart maps names to [`TypeRef`] values
//! (builtin, model, named value or union) and applies substitutions keyed by
//! the resolved [`TypeRef`]. The resolution order mirrors Ruby's
//! `TypeResolver.resolve`:
//!
//! 1. the context's own registry (then the context's substitutions);
//! 2. each fallback context in order, recursively (then the calling context's
//!    substitutions);
//! 3. the legacy builtin registry;
//! 4. CamelCase constant lookup for builtin names (materializing only);
//! 5. an [`ResolutionError`] naming the context and available types.
//!
//! Ruby class objects, `Object.const_get` materialization and the global
//! live registry objects remain Ruby-host mechanisms.
use crate::contracts::{BuiltinType, TypeRef};
use std::fmt;

/// Portable registry: type name -> resolved type reference.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypeRegistry {
    types: std::collections::BTreeMap<String, TypeRef>,
}

impl TypeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a type name, replacing any existing entry (Ruby `merge`).
    pub fn register(&mut self, name: impl AsRef<str>, target: TypeRef) {
        self.types.insert(normalize_name(name.as_ref()), target);
    }

    /// Builder form of [`Self::register`].
    pub fn with(mut self, name: impl AsRef<str>, target: TypeRef) -> Self {
        self.register(name, target);
        self
    }

    pub fn lookup(&self, name: &str) -> Option<&TypeRef> {
        self.types.get(&normalize_name(name))
    }

    pub fn registered(&self, name: &str) -> bool {
        self.lookup(name).is_some()
    }

    /// Registered names in deterministic (sorted) order.
    pub fn names(&self) -> Vec<String> {
        self.types.keys().cloned().collect()
    }

    /// A registry holding the builtin types Ruby's default context exposes.
    pub fn builtin_default() -> Self {
        let mut registry = Self::new();
        for (name, builtin) in BUILTIN_TYPE_CODES {
            registry.register(
                name,
                TypeRef::Builtin {
                    name: (*builtin).clone(),
                },
            );
        }
        registry
    }
}

/// Builtin entries Ruby registers in the default type context (`TYPE_CODES`).
const BUILTIN_TYPE_CODES: &[(&str, &BuiltinType)] = &[
    ("string", &BuiltinType::String),
    ("integer", &BuiltinType::Integer),
    ("float", &BuiltinType::Float),
    ("double", &BuiltinType::Float),
    ("int", &BuiltinType::Integer),
    ("decimal", &BuiltinType::Decimal),
    ("date", &BuiltinType::Date),
    ("time", &BuiltinType::Time),
    ("date_time", &BuiltinType::DateTime),
    ("time_without_date", &BuiltinType::TimeWithoutDate),
    ("boolean", &BuiltinType::Boolean),
    ("reference", &BuiltinType::Reference),
    ("hash", &BuiltinType::Hash),
    ("symbol", &BuiltinType::Symbol),
    ("duration", &BuiltinType::Duration),
    ("uri", &BuiltinType::Uri),
    ("qname", &BuiltinType::Qname),
    ("q_name", &BuiltinType::Qname),
    ("idrefs", &BuiltinType::IdRefs),
    ("nmtokens", &BuiltinType::NmTokens),
    ("base64_binary", &BuiltinType::Base64Binary),
    ("hex_binary", &BuiltinType::HexBinary),
    ("email_address", &BuiltinType::EmailAddress),
    ("hostname", &BuiltinType::Hostname),
    ("ip_v4_address", &BuiltinType::IpV4Address),
    ("ip_v6_address", &BuiltinType::IpV6Address),
    ("token", &BuiltinType::Token),
    ("uri_reference", &BuiltinType::UriReference),
    ("uuid", &BuiltinType::Uuid),
    ("non_negative_integer", &BuiltinType::NonNegativeInteger),
    ("positive_integer", &BuiltinType::PositiveInteger),
    ("date_with_timezone", &BuiltinType::DateWithTimezone),
    (
        "date_time_with_timezone",
        &BuiltinType::DateTimeWithTimezone,
    ),
    ("day_time_duration", &BuiltinType::DayTimeDuration),
    ("year_month_duration", &BuiltinType::YearMonthDuration),
    ("g_year", &BuiltinType::GYear),
    ("g_year_month", &BuiltinType::GYearMonth),
    ("g_month", &BuiltinType::GMonth),
    ("g_month_day", &BuiltinType::GMonthDay),
    ("g_day", &BuiltinType::GDay),
];

/// Every portable builtin wire name (the legacy `Type.lookup` fallback set).
const LEGACY_BUILTINS: &[(&str, &BuiltinType)] = &[
    ("string", &BuiltinType::String),
    ("token", &BuiltinType::Token),
    ("uri", &BuiltinType::Uri),
    ("email", &BuiltinType::Email),
    ("hostname", &BuiltinType::Hostname),
    ("ip", &BuiltinType::Ip),
    ("boolean", &BuiltinType::Boolean),
    ("integer", &BuiltinType::Integer),
    ("decimal", &BuiltinType::Decimal),
    ("rational", &BuiltinType::Rational),
    ("float", &BuiltinType::Float),
    ("date", &BuiltinType::Date),
    ("time", &BuiltinType::Time),
    ("date_time", &BuiltinType::DateTime),
    ("time_without_date", &BuiltinType::TimeWithoutDate),
    ("duration", &BuiltinType::Duration),
    ("qname", &BuiltinType::Qname),
    ("base64_binary", &BuiltinType::Base64Binary),
    ("hex_binary", &BuiltinType::HexBinary),
    ("symbol", &BuiltinType::Symbol),
    ("hash", &BuiltinType::Hash),
    ("email_address", &BuiltinType::EmailAddress),
    ("ip_v4_address", &BuiltinType::IpV4Address),
    ("ip_v6_address", &BuiltinType::IpV6Address),
    ("uuid", &BuiltinType::Uuid),
    ("reference", &BuiltinType::Reference),
    ("uri_reference", &BuiltinType::UriReference),
    ("date_with_timezone", &BuiltinType::DateWithTimezone),
    (
        "date_time_with_timezone",
        &BuiltinType::DateTimeWithTimezone,
    ),
    ("day_time_duration", &BuiltinType::DayTimeDuration),
    ("year_month_duration", &BuiltinType::YearMonthDuration),
    ("positive_integer", &BuiltinType::PositiveInteger),
    ("non_negative_integer", &BuiltinType::NonNegativeInteger),
    ("g_year", &BuiltinType::GYear),
    ("g_year_month", &BuiltinType::GYearMonth),
    ("g_month", &BuiltinType::GMonth),
    ("g_month_day", &BuiltinType::GMonthDay),
    ("g_day", &BuiltinType::GDay),
    ("idrefs", &BuiltinType::IdRefs),
    ("nmtokens", &BuiltinType::NmTokens),
];

fn normalize_name(name: &str) -> String {
    name.trim().trim_start_matches(':').to_owned()
}

fn legacy_builtin(name: &str) -> Option<TypeRef> {
    LEGACY_BUILTINS
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, builtin)| TypeRef::Builtin {
            name: (*builtin).clone(),
        })
}

/// CamelCase `Type.const_get` fallback (only when a string is materialized).
fn camel_builtin(name: &str) -> Option<TypeRef> {
    let mut chars = name.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_uppercase()) {
        return None;
    }
    let mut snake = String::new();
    let mut previous_lower = false;
    for character in name.chars() {
        if character.is_ascii_uppercase() {
            if previous_lower {
                snake.push('_');
            }
            snake.push(character.to_ascii_lowercase());
            previous_lower = false;
        } else {
            snake.push(character);
            previous_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
        }
    }
    legacy_builtin(&snake).or_else(|| {
        // Ruby constants such as IdRefs/NmTokens map to idrefs/nmtokens.
        legacy_builtin(&snake.replace('_', ""))
    })
}

/// One immutable portable substitution: resolved type `from` becomes `to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeSubstitution {
    pub from: TypeRef,
    pub to: TypeRef,
}

impl TypeSubstitution {
    pub fn new(from: TypeRef, to: TypeRef) -> Self {
        Self { from, to }
    }

    pub fn applies_to(&self, target: &TypeRef) -> bool {
        self.from == *target
    }

    pub fn apply(&self, target: &TypeRef) -> Option<TypeRef> {
        self.applies_to(target).then(|| self.to.clone())
    }
}

/// Immutable resolution context: a registry, substitutions and ordered
/// fallback contexts.
#[derive(Clone, Debug)]
pub struct TypeContext {
    id: String,
    registry: TypeRegistry,
    substitutions: Vec<TypeSubstitution>,
    fallback_contexts: Vec<TypeContext>,
}

impl PartialEq for TypeContext {
    fn eq(&self, other: &Self) -> bool {
        // Ruby TypeContext#== compares the context id.
        self.id == other.id
    }
}
impl Eq for TypeContext {}

impl TypeContext {
    pub fn new(
        id: impl Into<String>,
        registry: TypeRegistry,
        substitutions: Vec<TypeSubstitution>,
        fallback_contexts: Vec<TypeContext>,
    ) -> Self {
        Self {
            id: id.into().trim_start_matches(':').to_owned(),
            registry,
            substitutions,
            fallback_contexts,
        }
    }

    /// The default context: builtin types, no fallbacks and no substitutions.
    pub fn default_context() -> Self {
        Self::new(
            String::from("default"),
            TypeRegistry::builtin_default(),
            Vec::new(),
            Vec::new(),
        )
    }

    /// A context with only the supplied registry (no fallback to builtins).
    pub fn isolated(id: impl Into<String>, registry: TypeRegistry) -> Self {
        Self::new(id, registry, Vec::new(), Vec::new())
    }

    /// A context with its own registry and ordered fallbacks.
    pub fn derived(
        id: impl Into<String>,
        registry: TypeRegistry,
        fallback_to: Vec<TypeContext>,
        substitutions: Vec<TypeSubstitution>,
    ) -> Self {
        Self::new(id, registry, substitutions, fallback_to)
    }

    /// A copy with one additional substitution (the context is immutable).
    pub fn add_substitution(&self, from: TypeRef, to: TypeRef) -> Self {
        let mut substitutions = self.substitutions.clone();
        substitutions.push(TypeSubstitution::new(from, to));
        Self::new(
            self.id.clone(),
            self.registry.clone(),
            substitutions,
            self.fallback_contexts.clone(),
        )
    }

    /// A copy with the supplied fallback contexts.
    pub fn with_fallbacks(&self, fallback_to: Vec<TypeContext>) -> Self {
        Self::new(
            self.id.clone(),
            self.registry.clone(),
            self.substitutions.clone(),
            fallback_to,
        )
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn registry(&self) -> &TypeRegistry {
        &self.registry
    }

    pub fn substitutions(&self) -> &[TypeSubstitution] {
        &self.substitutions
    }

    pub fn fallback_contexts(&self) -> &[TypeContext] {
        &self.fallback_contexts
    }

    pub fn has_fallbacks(&self) -> bool {
        !self.fallback_contexts.is_empty()
    }

    pub fn fallback_ids(&self) -> Vec<&str> {
        self.fallback_contexts
            .iter()
            .map(|context| context.id.as_str())
            .collect()
    }

    pub fn has_type(&self, name: &str) -> bool {
        self.registry.registered(name)
    }

    pub fn lookup_local(&self, name: &str) -> Option<&TypeRef> {
        self.registry.lookup(name)
    }

    pub fn substitution_for(&self, target: &TypeRef) -> Vec<&TypeSubstitution> {
        self.substitutions
            .iter()
            .filter(|substitution| substitution.applies_to(target))
            .collect()
    }
}

/// Resolution failure naming the context and its available type names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolutionError {
    pub name: String,
    pub context_id: Option<String>,
    pub available_types: Vec<String>,
}

impl ResolutionError {
    pub fn unknown_type(name: &str, context: Option<&TypeContext>) -> Self {
        Self {
            name: name.to_owned(),
            context_id: context.map(|context| context.id().to_owned()),
            available_types: context
                .map(TypeResolver::available_type_names)
                .unwrap_or_default(),
        }
    }
}

impl fmt::Display for ResolutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.context_id {
            Some(id) => write!(
                f,
                "unknown type {} in context {id} (available types: {})",
                self.name,
                self.available_types.join(", ")
            ),
            None => write!(
                f,
                "unknown type {} (available types: {})",
                self.name,
                self.available_types.join(", ")
            ),
        }
    }
}

impl std::error::Error for ResolutionError {}

/// Stateless resolver mirroring Ruby's `Lutaml::Model::TypeResolver`.
pub struct TypeResolver;

impl TypeResolver {
    /// Resolve a type name through the primary registry, fallbacks, legacy
    /// builtins and the CamelCase constant fallback, then apply the calling
    /// context's substitutions.
    pub fn resolve(name: &str, context: Option<&TypeContext>) -> Result<TypeRef, ResolutionError> {
        let normalized = normalize_name(name);
        if let Some(context) = context {
            if let Some(target) = context.lookup_local(&normalized) {
                return Ok(apply_substitutions(target.clone(), Some(context)));
            }
        }
        if let Some(context) = context {
            for fallback in context.fallback_contexts() {
                if let Some(target) = resolve_from_fallback(&normalized, fallback) {
                    return Ok(apply_substitutions(target, Some(context)));
                }
            }
        }
        if let Some(target) = legacy_builtin(&normalized) {
            return Ok(apply_substitutions(target, context));
        }
        if let Some(target) = camel_builtin(name.trim().trim_start_matches(':')) {
            return Ok(apply_substitutions(target, context));
        }
        Err(ResolutionError::unknown_type(name, context))
    }

    /// Ruby's Class pass-through: an already resolved type is not looked up
    /// again, but the context's substitutions still apply.
    pub fn resolve_type(target: &TypeRef, context: Option<&TypeContext>) -> TypeRef {
        apply_substitutions(target.clone(), context)
    }

    pub fn resolvable(name: &str, context: Option<&TypeContext>) -> bool {
        Self::resolve(name, context).is_ok()
    }

    pub fn resolve_or_nil(name: &str, context: Option<&TypeContext>) -> Option<TypeRef> {
        Self::resolve(name, context).ok()
    }

    /// Local registry names of the context and its direct fallbacks, sorted
    /// and deduplicated (Ruby `available_type_names`).
    pub fn available_type_names(context: &TypeContext) -> Vec<String> {
        let mut names = context.registry().names();
        for fallback in context.fallback_contexts() {
            names.extend(fallback.registry().names());
        }
        names.sort();
        names.dedup();
        names
    }
}

fn resolve_from_fallback(name: &str, context: &TypeContext) -> Option<TypeRef> {
    if let Some(target) = context.lookup_local(name) {
        return Some(target.clone());
    }
    for fallback in context.fallback_contexts() {
        if let Some(target) = resolve_from_fallback(name, fallback) {
            return Some(target);
        }
    }
    None
}

fn apply_substitutions(target: TypeRef, context: Option<&TypeContext>) -> TypeRef {
    let Some(context) = context else {
        return target;
    };
    // Ruby builds the substitution hash with Hash#to_h: a later rule for the
    // same source replaces an earlier one.
    context
        .substitutions()
        .iter()
        .rev()
        .find_map(|substitution| substitution.apply(&target))
        .unwrap_or(target)
}
