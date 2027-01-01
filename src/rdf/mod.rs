//! Portable RDF vocabulary and linked-data transform (JSON-LD / YAML-LD).
//!
//! Ruby's RDF mapping DSL binds Ruby classes, namespace classes and subject
//! Procs. The portable Rust contract represents the same declarations as data:
//! namespaces, predicated rules, member rules and a `{attribute}` subject
//! template. The linked-data transform produces and consumes the same JSON
//! value shapes as `Lutaml::Rdf::LinkedDataTransform`.

use crate::contracts::{
    ContractError, ErrorReason, RdfContextDeclaration, RdfMappingDeclaration,
    RdfMemberLinkDeclaration, RdfMemberLinkSpec, RdfPredicateDeclaration, RdfPredicateKind,
    RdfTermDeclaration, RDF_MAPPING_VERSION,
};
use crate::values::facets::ruby_to_s;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// The RDF type predicate IRI.
pub const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
/// The XML Schema integer datatype IRI.
pub const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
/// The XML Schema double datatype IRI.
pub const XSD_DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";
/// The XML Schema boolean datatype IRI.
pub const XSD_BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";

/// A named RDF namespace (Ruby `Rdf::Namespace` subclass metadata).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Namespace {
    pub uri: String,
    pub prefix: String,
}

impl Namespace {
    pub fn new(uri: impl Into<String>, prefix: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            prefix: prefix.into(),
        }
    }

    /// Expands `prefix:local` through the supplied set, or returns the input.
    pub fn resolve_compact_iri(compact: &str, namespaces: &[Namespace]) -> String {
        let Some((prefix, local)) = compact.split_once(':') else {
            return compact.to_owned();
        };
        namespaces
            .iter()
            .find(|namespace| namespace.prefix == prefix)
            .map(|namespace| format!("{}{local}", namespace.uri))
            .unwrap_or_else(|| compact.to_owned())
    }
}

/// Prefix-indexed namespace table in insertion order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamespaceSet {
    namespaces: Vec<Namespace>,
}

impl NamespaceSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_namespaces(
        namespaces: impl IntoIterator<Item = Namespace>,
    ) -> Result<Self, RdfError> {
        let mut set = Self::new();
        for namespace in namespaces {
            set.add(namespace)?;
        }
        Ok(set)
    }

    pub fn add(&mut self, namespace: Namespace) -> Result<(), RdfError> {
        if let Some(existing) = self
            .namespaces
            .iter()
            .find(|candidate| candidate.prefix == namespace.prefix)
        {
            if existing != &namespace {
                return Err(RdfError::Protocol(format!(
                    "Prefix '{}' conflicts: {} vs {}",
                    namespace.prefix, existing.uri, namespace.uri
                )));
            }
            return Ok(());
        }
        self.namespaces.push(namespace);
        Ok(())
    }

    pub fn get(&self, prefix: &str) -> Option<&Namespace> {
        self.namespaces
            .iter()
            .find(|namespace| namespace.prefix == prefix)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Namespace> {
        self.namespaces.iter()
    }

    pub fn len(&self) -> usize {
        self.namespaces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.namespaces.is_empty()
    }

    pub fn resolve_compact_iri(&self, compact: &str) -> String {
        Namespace::resolve_compact_iri(compact, &self.namespaces)
    }

    /// Compacts a full IRI to `prefix:local` using the first matching namespace.
    pub fn compact(&self, full_uri: &str) -> Option<String> {
        self.namespaces.iter().find_map(|namespace| {
            full_uri
                .strip_prefix(&namespace.uri)
                .map(|local| format!("{}:{local}", namespace.prefix))
        })
    }

    pub fn merge(&mut self, other: &NamespaceSet) -> Result<(), RdfError> {
        for namespace in &other.namespaces {
            self.add(namespace.clone())?;
        }
        Ok(())
    }
}

/// An RDF IRI value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Iri(pub String);

impl Iri {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expand(&self, namespaces: &NamespaceSet) -> String {
        namespaces.resolve_compact_iri(&self.0)
    }

    pub fn compact(&self, namespaces: &NamespaceSet) -> Option<String> {
        namespaces.compact(&self.0)
    }
}

impl fmt::Display for Iri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An RDF literal with an optional datatype or language tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Literal {
    pub value: String,
    pub datatype: Option<String>,
    pub language: Option<String>,
}

impl Literal {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            datatype: None,
            language: None,
        }
    }

    pub fn with_language(value: impl Into<String>, language: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            datatype: None,
            language: Some(language.into()),
        }
    }

    pub fn with_datatype(value: impl Into<String>, datatype: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            datatype: Some(datatype.into()),
            language: None,
        }
    }

    /// Turtle spelling with Ruby `Rdf::Literal#to_turtle` escaping.
    pub fn to_turtle(&self) -> String {
        let escaped = escape_turtle(&self.value);
        if let Some(language) = &self.language {
            format!("\"{escaped}\"@{language}")
        } else if let Some(datatype) = &self.datatype {
            format!("\"{escaped}\"^^<{datatype}>")
        } else {
            format!("\"{escaped}\"")
        }
    }

    /// Ruby `LanguageTagged#language_tag`.
    pub fn language_tag(&self) -> Option<&str> {
        self.language.as_deref()
    }

    /// JSON-LD term shape: plain value, or `@value` with `@language`/`@type`.
    pub fn to_jsonld_term(&self) -> Value {
        if let (Some(language), None) = (&self.language, &self.datatype) {
            let mut map = Map::new();
            map.insert("@value".into(), Value::String(self.value.clone()));
            map.insert("@language".into(), Value::String(language.clone()));
            Value::Object(map)
        } else if let Some(datatype) = &self.datatype {
            let mut map = Map::new();
            map.insert("@value".into(), Value::String(self.value.clone()));
            map.insert("@type".into(), Value::String(datatype.clone()));
            Value::Object(map)
        } else {
            Value::String(self.value.clone())
        }
    }
}

fn escape_turtle(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// One JSON-LD term definition transform (Ruby `Lutaml::Rdf::TermDefinition`).
///
/// `container` is the bare token Ruby receives (`language`, `set`, ...); the
/// context hash renders it with a leading `@`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermDefinition {
    pub name: String,
    pub id: Option<String>,
    pub term_type: Option<String>,
    pub container: Option<String>,
    pub language: Option<String>,
    pub reverse: bool,
}

impl TermDefinition {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            id: None,
            term_type: None,
            container: None,
            language: None,
            reverse: false,
        }
    }

    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn term_type(mut self, term_type: impl Into<String>) -> Self {
        self.term_type = Some(term_type.into());
        self
    }

    pub fn container(mut self, container: impl Into<String>) -> Self {
        self.container = Some(container.into());
        self
    }

    pub fn language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    pub fn reverse(mut self, reverse: bool) -> Self {
        self.reverse = reverse;
        self
    }

    /// Ruby `TermDefinition#simple_mapping?`: a term with only an `id` renders
    /// as `name => id`; any other field renders the definition object.
    pub fn simple_mapping(&self) -> bool {
        self.id.is_some()
            && self.term_type.is_none()
            && self.container.is_none()
            && self.language.is_none()
            && !self.reverse
    }

    /// The term definition value (Ruby `TermDefinition#to_context_hash` value).
    pub fn to_context_value(&self) -> Value {
        if self.simple_mapping() {
            return Value::String(self.id.clone().unwrap_or_default());
        }
        let mut defn = Map::new();
        if let Some(id) = &self.id {
            defn.insert("@id".into(), Value::String(id.clone()));
        }
        if let Some(term_type) = &self.term_type {
            defn.insert("@type".into(), Value::String(term_type.clone()));
        }
        if let Some(container) = &self.container {
            defn.insert("@container".into(), Value::String(format!("@{container}")));
        }
        if let Some(language) = &self.language {
            defn.insert("@language".into(), Value::String(language.clone()));
        }
        if self.reverse {
            defn.insert("@reverse".into(), Value::Bool(true));
        }
        Value::Object(defn)
    }

    /// Ruby `TermDefinition#to_context_hash`.
    pub fn to_context_hash(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert(self.name.clone(), self.to_context_value());
        out
    }

    pub fn from_declaration(decl: &RdfTermDeclaration) -> Self {
        Self {
            name: decl.name.clone(),
            id: decl.id.clone(),
            term_type: decl.term_type.clone(),
            container: decl.container.clone(),
            language: decl.language.clone(),
            reverse: decl.reverse.unwrap_or(false),
        }
    }
}

/// JSON-LD context transform (Ruby `Lutaml::Rdf::Context`).
///
/// Prefixes and terms keep first-insertion order; re-declaring an existing
/// prefix or term replaces its value in place, matching Ruby Hash assignment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    prefixes: Vec<(String, String)>,
    terms: Vec<TermDefinition>,
    vocab: Option<String>,
    language: Option<String>,
    base: Option<String>,
}

impl Context {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ruby `Context#prefix(namespace_class)`: registers the namespace prefix.
    pub fn prefix(&mut self, namespace: &Namespace) -> &mut Self {
        self.prefix_uri(&namespace.prefix, &namespace.uri)
    }

    pub fn prefix_uri(&mut self, prefix: impl Into<String>, uri: impl Into<String>) -> &mut Self {
        let prefix = prefix.into();
        let uri = uri.into();
        if let Some(entry) = self.prefixes.iter_mut().find(|(name, _)| *name == prefix) {
            entry.1 = uri;
        } else {
            self.prefixes.push((prefix, uri));
        }
        self
    }

    /// Ruby `Context#vocab(uri)`.
    pub fn set_vocab(&mut self, uri: impl Into<String>) -> &mut Self {
        self.vocab = Some(uri.into());
        self
    }

    /// Ruby `Context#language(lang)`.
    pub fn set_language(&mut self, language: impl Into<String>) -> &mut Self {
        self.language = Some(language.into());
        self
    }

    /// Ruby `Context#base(uri)`.
    pub fn set_base(&mut self, base: impl Into<String>) -> &mut Self {
        self.base = Some(base.into());
        self
    }

    /// Ruby `Context#term(name, ...)`.
    pub fn term(&mut self, definition: TermDefinition) -> &mut Self {
        if let Some(existing) = self
            .terms
            .iter_mut()
            .find(|term| term.name == definition.name)
        {
            *existing = definition;
        } else {
            self.terms.push(definition);
        }
        self
    }

    pub fn vocab(&self) -> Option<&str> {
        self.vocab.as_deref()
    }

    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    pub fn base(&self) -> Option<&str> {
        self.base.as_deref()
    }

    pub fn prefix_value(&self, prefix: &str) -> Option<&str> {
        self.prefixes
            .iter()
            .find(|(name, _)| name == prefix)
            .map(|(_, uri)| uri.as_str())
    }

    pub fn prefixes(&self) -> &[(String, String)] {
        &self.prefixes
    }

    pub fn terms(&self) -> &[TermDefinition] {
        &self.terms
    }

    pub fn term_definition(&self, name: &str) -> Option<&TermDefinition> {
        self.terms.iter().find(|term| term.name == name)
    }

    /// Ruby `Context#to_hash`: `@vocab`, `@language`, `@base`, then prefixes in
    /// insertion order, then terms in insertion order.
    pub fn to_hash(&self) -> Map<String, Value> {
        let mut hash = Map::new();
        if let Some(vocab) = &self.vocab {
            hash.insert("@vocab".into(), Value::String(vocab.clone()));
        }
        if let Some(language) = &self.language {
            hash.insert("@language".into(), Value::String(language.clone()));
        }
        if let Some(base) = &self.base {
            hash.insert("@base".into(), Value::String(base.clone()));
        }
        for (prefix, uri) in &self.prefixes {
            hash.insert(prefix.clone(), Value::String(uri.clone()));
        }
        for term in &self.terms {
            hash.insert(term.name.clone(), term.to_context_value());
        }
        hash
    }

    /// Ruby `Context#resolve`: compact IRI through prefixes, then a declared
    /// term's `id`, then `@vocab`; unknown input returns `None`.
    pub fn resolve(&self, term_name: &str) -> Option<String> {
        if let Some((prefix, local)) = term_name.split_once(':') {
            return self.prefix_value(prefix).map(|uri| format!("{uri}{local}"));
        }
        if let Some(term) = self.term_definition(term_name) {
            return term.id.clone();
        }
        self.vocab
            .as_ref()
            .map(|vocab| format!("{vocab}{term_name}"))
    }

    /// Applies another context over this one. Ruby Hash assignment semantics:
    /// existing prefixes/terms keep their position while the incoming value
    /// replaces them; new entries append in the incoming order.
    pub fn merge(&mut self, other: &Context) {
        if let Some(vocab) = &other.vocab {
            self.vocab = Some(vocab.clone());
        }
        if let Some(language) = &other.language {
            self.language = Some(language.clone());
        }
        if let Some(base) = &other.base {
            self.base = Some(base.clone());
        }
        for (prefix, uri) in &other.prefixes {
            self.prefix_uri(prefix.clone(), uri.clone());
        }
        for term in &other.terms {
            self.term(term.clone());
        }
    }

    /// Builds the explicit context transform carried by `mappings.rdf.context`.
    pub fn from_declaration(decl: &RdfContextDeclaration) -> Self {
        let mut context = Self::new();
        if let Some(vocab) = &decl.vocab {
            context.set_vocab(vocab.clone());
        }
        if let Some(language) = &decl.language {
            context.set_language(language.clone());
        }
        if let Some(base) = &decl.base {
            context.set_base(base.clone());
        }
        for term in &decl.terms {
            context.term(TermDefinition::from_declaration(term));
        }
        context
    }
}

type HostResolver = Arc<dyn Fn(&Value) -> String + Send + Sync>;

/// Trusted host bindings for RDF declarations whose Ruby source is a Proc.
///
/// Ruby's `subject { |m| ... }` and `members ..., link: ->(m) { ... }` blocks
/// execute Ruby code. The portable wire names the binding instead
/// (`subject: { host: "name" }`, `link: { host: "name" }`); an embedder that
/// trusts a Rust implementation registers it here. An unbound name refuses
/// with the named `format.rdf.host-binding` clause.
#[derive(Clone, Default)]
pub struct RdfHostBindings {
    subjects: BTreeMap<String, HostResolver>,
    links: BTreeMap<String, HostResolver>,
}

impl fmt::Debug for RdfHostBindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RdfHostBindings")
            .field("subjects", &self.subjects.keys().collect::<Vec<_>>())
            .field("links", &self.links.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl RdfHostBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subject(
        mut self,
        name: impl Into<String>,
        resolve: impl Fn(&Value) -> String + Send + Sync + 'static,
    ) -> Self {
        self.subjects.insert(name.into(), Arc::new(resolve));
        self
    }

    pub fn member_link(
        mut self,
        name: impl Into<String>,
        resolve: impl Fn(&Value) -> String + Send + Sync + 'static,
    ) -> Self {
        self.links.insert(name.into(), Arc::new(resolve));
        self
    }

    pub fn has_subject(&self, name: &str) -> bool {
        self.subjects.contains_key(name)
    }

    pub fn has_member_link(&self, name: &str) -> bool {
        self.links.contains_key(name)
    }

    pub fn resolve_subject(&self, name: &str, instance: &Value) -> Result<String, RdfError> {
        self.subjects
            .get(name)
            .map(|resolve| resolve(instance))
            .ok_or_else(|| RdfError::HostBinding {
                kind: "subject",
                name: name.to_owned(),
            })
    }

    pub fn resolve_member_link(&self, name: &str, member: &Value) -> Result<String, RdfError> {
        self.links
            .get(name)
            .map(|resolve| resolve(member))
            .ok_or_else(|| RdfError::HostBinding {
                kind: "member link",
                name: name.to_owned(),
            })
    }
}

/// How a predicate value is represented in linked data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PredicateKind {
    #[default]
    Plain,
    LangTagged,
    UriReference,
}

/// One `predicate` mapping rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PredicateRule {
    pub predicate_name: String,
    /// The namespace URI the predicate belongs to.
    pub namespace_uri: String,
    pub to: String,
    pub kind: PredicateKind,
}

impl PredicateRule {
    pub fn new(
        predicate_name: impl Into<String>,
        namespace_uri: impl Into<String>,
        to: impl Into<String>,
    ) -> Self {
        Self {
            predicate_name: predicate_name.into(),
            namespace_uri: namespace_uri.into(),
            to: to.into(),
            kind: PredicateKind::Plain,
        }
    }

    pub fn uri(&self) -> String {
        format!("{}{}", self.namespace_uri, self.predicate_name)
    }

    pub fn lang_tagged(mut self) -> Self {
        self.kind = PredicateKind::LangTagged;
        self
    }

    pub fn uri_reference(mut self) -> Self {
        self.kind = PredicateKind::UriReference;
        self
    }

    pub fn prefixed_name(&self, prefixes: &NamespaceSet) -> Option<String> {
        prefixes
            .iter()
            .find(|namespace| namespace.uri == self.namespace_uri)
            .map(|namespace| format!("{}:{}", namespace.prefix, self.predicate_name))
    }
}

/// One `members` rule linking nested model values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRule {
    pub attr_name: String,
    pub predicate_name: Option<String>,
    pub namespace_uri: Option<String>,
    pub link: Option<String>,
    /// Name of a trusted host binding replacing a Ruby `link: ->(m) { ... }`
    /// Proc. An unbound name refuses with `format.rdf.host-binding`.
    pub link_host: Option<String>,
}

impl MemberRule {
    pub fn new(attr_name: impl Into<String>) -> Self {
        Self {
            attr_name: attr_name.into(),
            predicate_name: None,
            namespace_uri: None,
            link: None,
            link_host: None,
        }
    }

    pub fn with_predicate(
        mut self,
        name: impl Into<String>,
        namespace_uri: impl Into<String>,
    ) -> Self {
        self.predicate_name = Some(name.into());
        self.namespace_uri = Some(namespace_uri.into());
        self
    }

    pub fn with_link(mut self, link: impl Into<String>) -> Self {
        self.link = Some(link.into());
        self
    }

    pub fn with_link_host(mut self, name: impl Into<String>) -> Self {
        self.link_host = Some(name.into());
        self
    }

    pub fn linked(&self) -> bool {
        self.predicate_name.is_some() || self.link.is_some() || self.link_host.is_some()
    }

    pub fn linked_predicate_uri(&self) -> Option<String> {
        self.predicate_name.as_ref().and_then(|name| {
            self.namespace_uri
                .as_ref()
                .map(|uri| format!("{uri}{name}"))
        })
    }

    /// Predicate URI for a link declaration resolved through the namespace set.
    pub fn link_predicate_uri(&self, namespaces: &NamespaceSet) -> Option<String> {
        if self.predicate_name.is_some() {
            return self.linked_predicate_uri();
        }
        self.link.as_ref().map(|link| {
            if link.contains(':') {
                namespaces.resolve_compact_iri(link)
            } else {
                link.clone()
            }
        })
    }

    /// Ruby `MemberRule#link_predicate_for` with a trusted host-binding table
    /// standing in for a `link:` Proc.
    pub fn link_predicate_for(
        &self,
        member: &Value,
        namespaces: &NamespaceSet,
        bindings: &RdfHostBindings,
    ) -> Result<Option<String>, RdfError> {
        if self.predicate_name.is_some() {
            return Ok(self.linked_predicate_uri());
        }
        if let Some(link) = &self.link {
            return Ok(Some(namespaces.resolve_compact_iri(link)));
        }
        if let Some(host) = &self.link_host {
            let raw = bindings.resolve_member_link(host, member)?;
            return Ok(Some(namespaces.resolve_compact_iri(&raw)));
        }
        Ok(None)
    }

    /// Ruby `MemberRule#resolve_link_uri`.
    pub fn resolve_link_uri(
        &self,
        member: &Value,
        namespaces: &NamespaceSet,
        bindings: &RdfHostBindings,
    ) -> Result<Option<String>, RdfError> {
        self.link_predicate_for(member, namespaces, bindings)
    }

    /// The resource key used in JSON-LD for linked members.
    pub fn member_key(&self) -> String {
        if let Some(name) = &self.predicate_name {
            name.clone()
        } else if let Some(link) = &self.link {
            link.split(':').next_back().unwrap_or(link).to_owned()
        } else {
            // Ruby `member_key` falls back to the attribute name for Proc
            // links and unlinked member rules.
            self.attr_name.clone()
        }
    }
}

/// A portable RDF mapping declaration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RdfMapping {
    pub namespaces: NamespaceSet,
    /// Portable `{attribute}` subject template; arbitrary Ruby Procs are host-only.
    pub subject: Option<String>,
    /// Trusted host binding name replacing a Ruby `subject { ... }` Proc.
    pub subject_host: Option<String>,
    pub types: Vec<String>,
    pub predicates: Vec<PredicateRule>,
    pub members: Vec<MemberRule>,
    /// Explicit context term transforms, applied over the derived context.
    pub context: Context,
}

fn rdf_protocol(detail: impl Into<String>) -> RdfError {
    RdfError::Protocol(detail.into())
}

impl RdfMapping {
    pub fn namespace(&mut self, namespace: Namespace) -> Result<(), RdfError> {
        self.namespaces.add(namespace)
    }

    pub fn subject(mut self, template: impl Into<String>) -> Self {
        self.subject = Some(template.into());
        self
    }

    pub fn subject_host(mut self, name: impl Into<String>) -> Self {
        self.subject_host = Some(name.into());
        self
    }

    pub fn with_context(mut self, context: Context) -> Self {
        self.context = context;
        self
    }

    pub fn types(mut self, types: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.types = types.into_iter().map(Into::into).collect();
        self
    }

    pub fn predicate(mut self, rule: PredicateRule) -> Self {
        self.predicates.push(rule);
        self
    }

    pub fn member(mut self, rule: MemberRule) -> Self {
        self.members.push(rule);
        self
    }

    pub fn has_types_or_predicates(&self) -> bool {
        !self.types.is_empty() || !self.predicates.is_empty()
    }

    /// Whether the mapping declares a subject (a template or a host binding).
    pub fn has_subject(&self) -> bool {
        self.subject.is_some() || self.subject_host.is_some()
    }

    /// Resolves every declared type compact IRI through the namespace set
    /// (Ruby `Rdf::Transform#resolve_type_uris`).
    pub fn resolve_type_uris(&self) -> Vec<String> {
        self.types
            .iter()
            .map(|value| self.namespaces.resolve_compact_iri(value))
            .collect()
    }

    /// Builds a runtime mapping from a validated `mappings.rdf` declaration.
    ///
    /// The tree validator already refused malformed declarations; these checks
    /// keep direct typed callers on the same named errors as Ruby's mapping
    /// constructors (`ArgumentError` messages preserved).
    pub fn from_declaration(decl: &RdfMappingDeclaration) -> Result<Self, RdfError> {
        if decl.version != RDF_MAPPING_VERSION {
            return Err(rdf_protocol(format!(
                "unsupported RDF mapping version {}",
                decl.version
            )));
        }
        let mut mapping = Self::default();
        for namespace in &decl.namespaces {
            if namespace.prefix.is_empty() || namespace.uri.is_empty() {
                return Err(rdf_protocol(
                    "RDF namespace prefix and uri must be nonempty",
                ));
            }
            mapping.namespace(Namespace::new(
                namespace.uri.clone(),
                namespace.prefix.clone(),
            ))?;
        }
        if let Some(subject) = &decl.subject {
            match (&subject.template, &subject.host) {
                (Some(template), None) => mapping.subject = Some(template.clone()),
                (None, Some(host)) => mapping.subject_host = Some(host.clone()),
                (Some(_), Some(_)) => {
                    return Err(rdf_protocol("subject declares both template and host"))
                }
                (None, None) => return Err(rdf_protocol("subject requires template or host")),
            }
        }
        for value in &decl.types {
            if value.is_empty() {
                return Err(rdf_protocol("RDF type must not be empty"));
            }
            mapping.types.push(value.clone());
        }
        for predicate in &decl.predicates {
            mapping
                .predicates
                .push(predicate_from_declaration(predicate, &mapping.namespaces)?);
        }
        for member in &decl.members {
            mapping
                .members
                .push(member_from_declaration(member, &mapping.namespaces)?);
        }
        if let Some(context) = &decl.context {
            mapping.context = Context::from_declaration(context);
        }
        Ok(mapping)
    }

    /// The effective JSON-LD context: namespaces, predicate terms and member
    /// link terms derived as `LinkedDataTransform` builds them, then explicit
    /// `context` term transforms applied over the derived entries.
    pub fn jsonld_context(&self) -> Context {
        let mut context = Context::new();
        for namespace in self.namespaces.iter() {
            context.prefix(namespace);
        }
        for rule in &self.predicates {
            let mut definition = TermDefinition::new(rule.predicate_name.clone()).id(rule.uri());
            match rule.kind {
                PredicateKind::Plain => {}
                PredicateKind::UriReference => {
                    definition = definition.term_type("@id");
                }
                PredicateKind::LangTagged => {
                    definition = definition.container("language");
                }
            }
            context.term(definition);
        }
        for member in &self.members {
            if let (Some(name), Some(uri)) = (&member.predicate_name, member.linked_predicate_uri())
            {
                context.term(TermDefinition::new(name.clone()).id(uri).term_type("@id"));
            }
        }
        context.merge(&self.context);
        context
    }

    fn resolve_template(&self, template: &str, instance: &Value) -> Result<String, RdfError> {
        let mut out = String::new();
        let mut rest = template;
        loop {
            match (rest.find('{'), rest.find('}')) {
                (Some(open), Some(close)) if close < open => {
                    return Err(rdf_protocol(format!(
                        "subject template {template:?} has an unmatched '}}'"
                    )))
                }
                (Some(open), _) => {
                    out.push_str(&rest[..open]);
                    let after = &rest[open + 1..];
                    let Some(close) = after.find('}') else {
                        return Err(rdf_protocol(format!(
                            "subject template {template:?} has an unclosed placeholder"
                        )));
                    };
                    let attribute = &after[..close];
                    if attribute.is_empty() || attribute.contains(['{', '}']) {
                        return Err(rdf_protocol(format!(
                            "subject template {template:?} has a malformed placeholder"
                        )));
                    }
                    let Some(value) = instance.get(attribute) else {
                        return Err(rdf_protocol(format!(
                            "subject template attribute {attribute:?} is missing"
                        )));
                    };
                    // Ruby string interpolation calls `to_s` on the value.
                    out.push_str(&ruby_to_s(value));
                    rest = &after[close + 1..];
                }
                (None, Some(_)) => {
                    return Err(rdf_protocol(format!(
                        "subject template {template:?} has an unmatched '}}'"
                    )))
                }
                (None, None) => {
                    out.push_str(rest);
                    return Ok(out);
                }
            }
        }
    }

    /// Resolves the portable subject template (or template-less default) with
    /// no host bindings installed. A host-bound subject refuses.
    pub fn resolve_subject(&self, instance: &Value) -> Result<Option<String>, RdfError> {
        self.resolve_subject_with_bindings(instance, &RdfHostBindings::default())
    }

    /// Resolves the subject through a `{attribute}` template or a named
    /// trusted host binding (Ruby `Rdf::Transform#resolve_subject_uri`).
    pub fn resolve_subject_with_bindings(
        &self,
        instance: &Value,
        bindings: &RdfHostBindings,
    ) -> Result<Option<String>, RdfError> {
        if let Some(template) = &self.subject {
            return self.resolve_template(template, instance).map(Some);
        }
        if let Some(host) = &self.subject_host {
            return bindings.resolve_subject(host, instance).map(Some);
        }
        Ok(None)
    }
}

fn predicate_kind_from_declaration(
    predicate: &RdfPredicateDeclaration,
) -> Result<PredicateKind, RdfError> {
    let lang_tagged = predicate.lang_tagged == Some(true);
    let uri_reference = predicate.uri_reference == Some(true);
    if lang_tagged && uri_reference {
        return Err(rdf_protocol(
            "lang_tagged and uri_reference are mutually exclusive",
        ));
    }
    let flagged = predicate.lang_tagged.is_some() || predicate.uri_reference.is_some();
    let flag_kind = if lang_tagged {
        PredicateKind::LangTagged
    } else if uri_reference {
        PredicateKind::UriReference
    } else {
        PredicateKind::Plain
    };
    let kind = predicate.kind.map(|kind| match kind {
        RdfPredicateKind::Plain => PredicateKind::Plain,
        RdfPredicateKind::LangTagged => PredicateKind::LangTagged,
        RdfPredicateKind::UriReference => PredicateKind::UriReference,
    });
    match (kind, flagged) {
        (Some(kind), true) if kind != flag_kind => Err(rdf_protocol(
            "predicate kind conflicts with lang_tagged/uri_reference",
        )),
        (Some(kind), _) => Ok(kind),
        (None, true) => Ok(flag_kind),
        (None, false) => Ok(PredicateKind::Plain),
    }
}

fn namespace_uri_from_declaration(
    namespace: Option<&String>,
    namespace_uri: Option<&String>,
    namespaces: &NamespaceSet,
) -> Result<String, RdfError> {
    match (namespace, namespace_uri) {
        (Some(prefix), None) => namespaces
            .get(prefix)
            .map(|namespace| namespace.uri.clone())
            .ok_or_else(|| rdf_protocol(format!("namespace prefix {prefix:?} is not declared"))),
        (None, Some(uri)) => {
            if uri.is_empty() {
                Err(rdf_protocol("namespace_uri must not be empty"))
            } else {
                Ok(uri.clone())
            }
        }
        (Some(_), Some(_)) => Err(rdf_protocol(
            "namespace and namespace_uri are mutually exclusive",
        )),
        (None, None) => Err(rdf_protocol("namespace must be a Rdf::Namespace subclass")),
    }
}

fn predicate_from_declaration(
    predicate: &RdfPredicateDeclaration,
    namespaces: &NamespaceSet,
) -> Result<PredicateRule, RdfError> {
    if predicate.predicate.is_empty() {
        return Err(rdf_protocol("predicate_name is required"));
    }
    if predicate.to.is_empty() {
        return Err(rdf_protocol(":to is required"));
    }
    let namespace_uri = namespace_uri_from_declaration(
        predicate.namespace.as_ref(),
        predicate.namespace_uri.as_ref(),
        namespaces,
    )?;
    let kind = predicate_kind_from_declaration(predicate)?;
    Ok(PredicateRule {
        predicate_name: predicate.predicate.clone(),
        namespace_uri,
        to: predicate.to.clone(),
        kind,
    })
}

fn member_from_declaration(
    member: &crate::contracts::RdfMemberDeclaration,
    namespaces: &NamespaceSet,
) -> Result<MemberRule, RdfError> {
    if member.attr.is_empty() {
        return Err(rdf_protocol("member attribute name is required"));
    }
    let mut rule = MemberRule::new(member.attr.clone());
    match &member.link {
        None => {}
        Some(RdfMemberLinkDeclaration::Compact(link)) => {
            if link.is_empty() {
                return Err(rdf_protocol("member link must not be empty"));
            }
            rule = rule.with_link(link.clone());
        }
        Some(RdfMemberLinkDeclaration::Spec(spec)) => {
            rule = member_link_from_spec(&rule, spec, namespaces)?;
        }
    }
    Ok(rule)
}

fn member_link_from_spec(
    rule: &MemberRule,
    spec: &RdfMemberLinkSpec,
    namespaces: &NamespaceSet,
) -> Result<MemberRule, RdfError> {
    match (&spec.host, &spec.predicate) {
        (Some(host), None) => {
            if spec.namespace.is_some() || spec.namespace_uri.is_some() {
                return Err(rdf_protocol(
                    "host binding cannot carry a predicate namespace",
                ));
            }
            if host.is_empty() {
                return Err(rdf_protocol("member link host binding name is empty"));
            }
            let mut next = MemberRule::clone(rule);
            next.link_host = Some(host.clone());
            Ok(next)
        }
        (Some(_), Some(_)) => Err(rdf_protocol(
            "predicate_name and link are mutually exclusive",
        )),
        (None, Some(predicate)) => {
            if predicate.is_empty() {
                return Err(rdf_protocol(
                    "namespace is required when predicate_name is provided",
                ));
            }
            let namespace_uri = namespace_uri_from_declaration(
                spec.namespace.as_ref(),
                spec.namespace_uri.as_ref(),
                namespaces,
            )
            .map_err(|error| match error {
                RdfError::Protocol(detail)
                    if detail == "namespace must be a Rdf::Namespace subclass" =>
                {
                    rdf_protocol("namespace is required when predicate_name is provided")
                }
                other => other,
            })?;
            let mut next = MemberRule::clone(rule);
            next.predicate_name = Some(predicate.clone());
            next.namespace_uri = Some(namespace_uri);
            Ok(next)
        }
        (None, None) => Err(rdf_protocol("member link requires predicate or host")),
    }
}

/// A model mapping with its member attribute mappings (Ruby class links).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RdfModel {
    pub mapping: RdfMapping,
    /// Nested model mappings keyed by the member attribute name.
    pub member_models: BTreeMap<String, RdfModel>,
    /// Attributes declared as collections (Ruby model attributes with
    /// `collection: true`); scalar transform values wrap into arrays.
    pub collections: Vec<String>,
}

impl RdfModel {
    pub fn new(mapping: RdfMapping) -> Self {
        Self {
            mapping,
            member_models: BTreeMap::new(),
            collections: Vec::new(),
        }
    }

    pub fn with_member(mut self, attr: impl Into<String>, model: RdfModel) -> Self {
        self.member_models.insert(attr.into(), model);
        self
    }

    /// Marks one attribute as a collection (scalar values become one-item
    /// arrays and have no effect on values already arrays).
    pub fn collection(mut self, attr: impl Into<String>) -> Self {
        let attr = attr.into();
        if !self.collections.contains(&attr) {
            self.collections.push(attr);
        }
        self
    }

    /// Builds a member-less runtime model from a validated `mappings.rdf`
    /// declaration. Callers attach nested member models with
    /// [`RdfModel::with_member`] and collection attributes with
    /// [`RdfModel::collection`].
    pub fn from_declaration(decl: &RdfMappingDeclaration) -> Result<Self, RdfError> {
        Ok(Self::new(RdfMapping::from_declaration(decl)?))
    }
}

/// Named RDF/linked-data failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RdfError {
    Protocol(String),
    Parse(String),
    /// A declaration names a trusted host binding the caller did not install.
    HostBinding {
        kind: &'static str,
        name: String,
    },
}

impl RdfError {
    /// The named refusal clause carried by this error, if any.
    pub fn refusal_clause(&self) -> Option<&'static str> {
        match self {
            Self::HostBinding { .. } => Some(crate::capability::FORMAT_RDF_HOST_BINDING.id),
            Self::Protocol(_) | Self::Parse(_) => None,
        }
    }

    /// Portable error reason for a contract boundary.
    pub fn reason(&self) -> ErrorReason {
        match self {
            Self::HostBinding { .. } => ErrorReason::UnsupportedMapping,
            Self::Protocol(_) | Self::Parse(_) => ErrorReason::InvalidDocument,
        }
    }

    /// Converts this RDF failure into the crate's structured contract error.
    pub fn to_contract_error(
        &self,
        format: &str,
        model_id: &str,
        location: &str,
    ) -> Box<ContractError> {
        Box::new(ContractError {
            reason: self.reason(),
            model_id: Some(model_id.to_owned()),
            attribute: None,
            format: Some(format.to_owned()),
            rule: None,
            location: location.to_owned(),
            klass: Some(model_id.to_owned()),
            detail: Some(self.to_string()),
        })
    }
}

impl fmt::Display for RdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protocol(message) | Self::Parse(message) => f.write_str(message),
            Self::HostBinding { kind, name } => f.write_str(&crate::capability::clause_detail(
                &crate::capability::FORMAT_RDF_HOST_BINDING,
                format!("{kind} host binding {name:?} is not installed"),
            )),
        }
    }
}

impl std::error::Error for RdfError {}

/// Ruby `to_s` of a scalar value (string interpolation, `value.to_s`).
fn stringify_scalar(value: &Value) -> String {
    ruby_to_s(value)
}

fn serialize_rdf_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(serialize_rdf_value).collect()),
        // Ruby keeps Integer, Float and booleans native and calls `to_s` on
        // everything else (including nil inside a collection).
        Value::Number(_) | Value::Bool(_) | Value::String(_) => value.clone(),
        other => Value::String(ruby_to_s(other)),
    }
}

fn extract_language(value: &Value) -> Option<String> {
    value
        .as_object()
        .and_then(|map| map.get("@language"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn language_value(value: &Value) -> String {
    value
        .as_object()
        .and_then(|map| map.get("@value"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| stringify_scalar(value))
}

fn serialize_predicate_value(value: &Value, rule: &PredicateRule) -> Value {
    match rule.kind {
        PredicateKind::UriReference => match value {
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| {
                        let mut map = Map::new();
                        map.insert("@id".into(), Value::String(stringify_scalar(item)));
                        Value::Object(map)
                    })
                    .collect(),
            ),
            other => {
                let mut map = Map::new();
                map.insert("@id".into(), Value::String(stringify_scalar(other)));
                Value::Object(map)
            }
        },
        PredicateKind::LangTagged => match value {
            Value::Array(items) => {
                let mut map = Map::new();
                for item in items {
                    if let Some(language) = extract_language(item) {
                        map.insert(language, Value::String(language_value(item)));
                    }
                }
                if map.is_empty() {
                    Value::Null
                } else {
                    Value::Object(map)
                }
            }
            other => match extract_language(other) {
                Some(language) => {
                    let mut map = Map::new();
                    map.insert(language, Value::String(language_value(other)));
                    Value::Object(map)
                }
                None => Value::String(stringify_scalar(other)),
            },
        },
        PredicateKind::Plain => serialize_rdf_value(value),
    }
}

fn each_member<'a>(instance: &'a Value, attr: &str) -> Vec<&'a Value> {
    match instance.get(attr) {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(value) => vec![value],
    }
}

fn build_resource_data(
    instance: &Value,
    model: &RdfModel,
    bindings: &RdfHostBindings,
) -> Result<Map<String, Value>, RdfError> {
    let mapping = &model.mapping;
    let mut result = Map::new();
    if !mapping.types.is_empty() {
        let types: Vec<Value> = mapping
            .types
            .iter()
            .map(|value| Value::String(value.clone()))
            .collect();
        result.insert(
            "@type".into(),
            if types.len() == 1 {
                types.into_iter().next().expect("one type")
            } else {
                Value::Array(types)
            },
        );
    }
    if let Some(subject) = mapping.resolve_subject_with_bindings(instance, bindings)? {
        result.insert("@id".into(), Value::String(subject));
    }
    for rule in &mapping.predicates {
        let Some(value) = instance.get(&rule.to) else {
            continue;
        };
        if value.is_null() || value.as_str() == Some("") {
            continue;
        }
        result.insert(
            rule.predicate_name.clone(),
            serialize_predicate_value(value, rule),
        );
    }
    for member in &mapping.members {
        if !member.linked() {
            continue;
        }
        let Some(child) = model.member_models.get(&member.attr_name) else {
            continue;
        };
        let mut refs = Vec::new();
        for value in each_member(instance, &member.attr_name) {
            // Ruby emits `{ "@id" => resolve_subject_uri(...) }` even when the
            // member mapping declares no subject (the value is nil → null).
            let uri = child
                .mapping
                .resolve_subject_with_bindings(value, bindings)?;
            let mut reference = Map::new();
            reference.insert("@id".into(), uri.map(Value::String).unwrap_or(Value::Null));
            refs.push(Value::Object(reference));
        }
        if !refs.is_empty() {
            result.insert(member.member_key(), Value::Array(refs));
        }
    }
    Ok(result)
}

fn collect_resources(
    instance: &Value,
    model: &RdfModel,
    graph: &mut Vec<Value>,
    bindings: &RdfHostBindings,
) -> Result<(), RdfError> {
    let resource = build_resource_data(instance, model, bindings)?;
    if !resource.is_empty() {
        graph.push(Value::Object(resource));
    }
    for member in &model.mapping.members {
        let Some(child) = model.member_models.get(&member.attr_name) else {
            continue;
        };
        for value in each_member(instance, &member.attr_name) {
            collect_resources(value, child, graph, bindings)?;
        }
    }
    Ok(())
}

fn merge_context_from_model(instance: &Value, model: &RdfModel, context: &mut Map<String, Value>) {
    for (key, value) in model.mapping.jsonld_context().to_hash() {
        context.insert(key, value);
    }
    for member in &model.mapping.members {
        let Some(child) = model.member_models.get(&member.attr_name) else {
            continue;
        };
        for value in each_member(instance, &member.attr_name) {
            merge_context_from_model(value, child, context);
        }
    }
}

/// Ruby `LinkedDataTransform#model_to_data` with no host bindings installed.
pub fn model_to_data(instance: &Value, model: &RdfModel) -> Result<Value, RdfError> {
    model_to_data_with_bindings(instance, model, &RdfHostBindings::default())
}

/// Ruby `LinkedDataTransform#model_to_data` with trusted host bindings for
/// declarations that name Ruby Proc equivalents.
pub fn model_to_data_with_bindings(
    instance: &Value,
    model: &RdfModel,
    bindings: &RdfHostBindings,
) -> Result<Value, RdfError> {
    let mapping = &model.mapping;
    let mut context = Map::new();
    merge_context_from_model(instance, model, &mut context);
    if !mapping.members.is_empty() {
        let mut graph = Vec::new();
        collect_resources(instance, model, &mut graph, bindings)?;
        let mut document = Map::new();
        document.insert("@context".into(), Value::Object(context));
        document.insert("@graph".into(), Value::Array(graph));
        return Ok(Value::Object(document));
    }
    let data = build_resource_data(instance, model, bindings)?;
    let mut document = Map::new();
    document.insert("@context".into(), Value::Object(context));
    for (key, value) in data {
        document.insert(key, value);
    }
    Ok(Value::Object(document))
}

/// Ruby `LinkedDataTransform#data_to_model`.
pub fn data_to_model(data: &Value, model: &RdfModel) -> Value {
    let mapping = &model.mapping;
    let mut hash = data.as_object().cloned().unwrap_or_default();
    if let Some(first) = hash
        .get("@graph")
        .and_then(Value::as_array)
        .and_then(|graph| graph.first())
    {
        hash = first.as_object().cloned().unwrap_or_default();
    }
    let mut attrs = Map::new();
    for rule in &mapping.predicates {
        let Some(value) = hash.get(&rule.predicate_name) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let converted = if rule.kind == PredicateKind::LangTagged {
            match value.as_object() {
                Some(map) => Value::Array(map.values().cloned().collect()),
                None => value.clone(),
            }
        } else {
            value.clone()
        };
        let converted = if model.collections.contains(&rule.to) && !converted.is_array() {
            Value::Array(vec![converted])
        } else {
            converted
        };
        attrs.insert(rule.to.clone(), converted);
    }
    Value::Object(attrs)
}
