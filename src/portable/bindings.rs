//! Ruby-mirrored binding tables for portable declarations.
//!
//! The Ruby exporter accepts two caller-owned, trusted tables while it projects
//! a class graph: [`DefaultBindings`] supplies declarative constants for opaque
//! (Proc or delegated) defaults, and [`PolymorphicBindings`] supplies finite
//! case maps for dynamic (default Proc) polymorphic class maps. Both tables are
//! trusted input, never derived from a document. This module ports the table
//! validation and refusal gates of `Lutaml::Model::Lml::Exporter::{DefaultBindings,
//! PolymorphicBindings}` so a Rust consumer refuses exactly what Ruby refuses.

use crate::contracts::InputFormat;
use crate::contracts::{ContractError, ContractResult, ErrorReason};
use crate::lml::tree::parse as parse_tree;
use crate::lml::Node;
use std::collections::{BTreeMap, BTreeSet};

const DERIVED_FORMATS: &[&str] = &["hash", "jsonl", "yamls", "lml"];

fn error(
    reason: ErrorReason,
    model_id: Option<&str>,
    detail: impl Into<String>,
) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: model_id.map(str::to_owned),
        attribute: None,
        format: None,
        rule: None,
        location: "/bindings".into(),
        klass: None,
        detail: Some(detail.into()),
    })
}

fn invalid(model_id: Option<&str>, detail: impl Into<String>) -> Box<ContractError> {
    error(ErrorReason::InvalidDocument, model_id, detail)
}

/// Ruby `RejectedError.show` for a string: quoted with escaping.
fn show(value: &str) -> String {
    format!("{value:?}")
}

/// `\A.+@[A-Za-z0-9_.:-]+\z`.
fn valid_model_id(id: &str) -> bool {
    id.rsplit_once('@').is_some_and(|(name, register)| {
        !name.is_empty()
            && !register.is_empty()
            && register
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
    })
}

fn node_to_value(node: &Node) -> ContractResult<serde_json::Value> {
    serde_json::to_value(node).map_err(|e| error(ErrorReason::InvalidDocument, None, e.to_string()))
}

/// Parse a JSON binding table with duplicate-key refusal, matching Ruby's
/// `Importer.reject_duplicate_keys!` behavior for table input.
fn parse_json_table(text: &str) -> ContractResult<serde_json::Value> {
    let node = parse_tree(text.as_bytes(), InputFormat::Json)?;
    node_to_value(&node)
}

/// Trusted declarative constants for opaque (Proc or delegated) defaults,
/// indexed by stable `Model@register` model ID and attribute name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DefaultBindings {
    entries: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
}

impl DefaultBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_json(text: &str) -> ContractResult<Self> {
        Self::from_value(&parse_json_table(text)?)
    }

    pub fn from_value(value: &serde_json::Value) -> ContractResult<Self> {
        let map = match value {
            serde_json::Value::Null => return Ok(Self::default()),
            serde_json::Value::Object(map) => map,
            _ => {
                return Err(invalid(
                    None,
                    "default bindings must be a Hash of model id => {attribute => constant}",
                ))
            }
        };
        let mut entries = BTreeMap::new();
        for (model_id, attributes) in map {
            if !valid_model_id(model_id) {
                return Err(invalid(
                    Some(model_id),
                    format!(
                        "default binding model id {} must be Name@register",
                        show(model_id)
                    ),
                ));
            }
            if entries.contains_key(model_id) {
                return Err(invalid(
                    Some(model_id),
                    format!("default bindings of {model_id} are declared twice"),
                ));
            }
            let attributes = attributes.as_object().filter(|a| !a.is_empty()).ok_or_else(|| {
                invalid(
                    Some(model_id),
                    format!(
                        "default bindings of {model_id} must be a non-empty Hash of attribute => constant"
                    ),
                )
            })?;
            let mut table = BTreeMap::new();
            for (name, constant) in attributes {
                if name.is_empty() {
                    return Err(invalid(
                        Some(model_id),
                        "default binding attribute name \"\" is empty",
                    ));
                }
                if table.contains_key(name) {
                    return Err(invalid(
                        Some(model_id),
                        format!("default binding {name} is declared twice"),
                    ));
                }
                table.insert(name.clone(), constant.clone());
            }
            entries.insert(model_id.clone(), table);
        }
        Ok(Self { entries })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn key(&self, model_id: &str, attribute: &str) -> bool {
        self.entries
            .get(model_id)
            .is_some_and(|attrs| attrs.contains_key(attribute))
    }

    pub fn value(&self, model_id: &str, attribute: &str) -> Option<&serde_json::Value> {
        self.entries
            .get(model_id)
            .and_then(|attrs| attrs.get(attribute))
    }

    pub fn entries(&self) -> &BTreeMap<String, BTreeMap<String, serde_json::Value>> {
        &self.entries
    }

    /// Refuse, by name, every binding that no exported attribute consumed.
    pub fn reject_unused(&self, used: &BTreeSet<(String, String)>) -> ContractResult<()> {
        for (model_id, attributes) in &self.entries {
            for attribute in attributes.keys() {
                if !used.contains(&(model_id.clone(), attribute.clone())) {
                    return Err(invalid(
                        Some(model_id),
                        format!(
                            "default binding {attribute} matched no Proc or delegated default of an exported model"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Check the binding table against a portable declaration draft, recording
    /// consumed bindings in `used`.
    ///
    /// Portable declarations carry resolved static (or absent) defaults, so a
    /// binding that names an exported attribute is a binding against a static
    /// or no-default attribute and is refused by name, exactly as Ruby's
    /// `bound_default` refuses a binding that targets a non-opaque default.
    pub fn apply_to_tree(
        &self,
        tree: &Node,
        used: &mut BTreeSet<(String, String)>,
    ) -> ContractResult<()> {
        let Some(models) = tree.get("models").and_then(Node::object) else {
            return self.reject_unused(used);
        };
        for (model_id, doc) in models {
            let Some(attributes) = doc.get("attributes").and_then(Node::array) else {
                continue;
            };
            for attribute in attributes {
                let Some(name) = attribute.get("name").and_then(Node::string) else {
                    continue;
                };
                if !self.key(model_id, name) {
                    continue;
                }
                used.insert((model_id.clone(), name.to_owned()));
                // A missing default member is the no-default attribute.
                let present = attribute
                    .get("default")
                    .and_then(|default| default.get("present"))
                    .is_some_and(|present| matches!(present, Node::Bool(true)));
                let detail = if present {
                    format!(
                        "attribute {name}: a default binding targets a declared constant default; bindings supply only Proc or delegated defaults"
                    )
                } else {
                    format!(
                        "attribute {name}: a default binding targets an attribute with no default; bindings supply only Proc or delegated defaults"
                    )
                };
                let mut err = *invalid(Some(model_id), detail);
                err.attribute = Some(name.to_owned());
                err.location = format!("/models/{model_id}/attributes/{name}/default");
                return Err(Box::new(err));
            }
        }
        self.reject_unused(used)
    }
}

/// One target named by a polymorphic case table: a class path (or an explicit
/// `Model@register` identifier).
pub type PolymorphicTarget = String;
/// Wire value => target for one rule.
pub type PolymorphicRuleTable = BTreeMap<String, PolymorphicTarget>;
/// Rule key => case table for one format.
pub type PolymorphicFormatTable = BTreeMap<String, PolymorphicRuleTable>;
type PolymorphicLookup<'a> = Option<((String, String, String), &'a PolymorphicRuleTable)>;

/// Trusted finite case maps for dynamic polymorphic class maps, indexed by
/// `Model@register` => format => rule key => wire value => target.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PolymorphicBindings {
    entries: BTreeMap<String, BTreeMap<String, PolymorphicFormatTable>>,
}

impl PolymorphicBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_json(text: &str) -> ContractResult<Self> {
        Self::from_value(&parse_json_table(text)?)
    }

    pub fn from_value(value: &serde_json::Value) -> ContractResult<Self> {
        let map = match value {
            serde_json::Value::Null => return Ok(Self::default()),
            serde_json::Value::Object(map) => map,
            _ => return Err(invalid(
                None,
                "polymorphic bindings must be a Hash of model id => format => rule key => cases",
            )),
        };
        let mut entries = BTreeMap::new();
        for (model_id, formats) in map {
            if !valid_model_id(model_id) {
                return Err(invalid(
                    Some(model_id),
                    format!(
                        "polymorphic binding model id {} must be Name@register",
                        show(model_id)
                    ),
                ));
            }
            if entries.contains_key(model_id) {
                return Err(invalid(
                    Some(model_id),
                    format!("polymorphic bindings of {model_id} are declared twice"),
                ));
            }
            let formats =
                formats
                    .as_object()
                    .filter(|f| !f.is_empty())
                    .ok_or_else(|| {
                        invalid(
                    Some(model_id),
                    format!("bindings of {model_id} must be a non-empty Hash of format => rules"),
                )
                    })?;
            let mut by_format = BTreeMap::new();
            for (format, rules) in formats {
                let rules = rules.as_object().filter(|r| !r.is_empty()).ok_or_else(|| {
                    invalid(
                        Some(model_id),
                        format!(
                            "bindings of {model_id}/{format} must be a non-empty Hash of rule key => cases"
                        ),
                    )
                })?;
                let mut by_rule = BTreeMap::new();
                for (key, table) in rules {
                    let label = format!("{format}/{key}");
                    let table = table.as_object().filter(|t| !t.is_empty()).ok_or_else(|| {
                        invalid(
                            Some(model_id),
                            format!(
                                "binding {label} must be a non-empty Hash of wire value => class"
                            ),
                        )
                    })?;
                    let mut cases = BTreeMap::new();
                    for (wire, target) in table {
                        if wire.is_empty() {
                            return Err(invalid(
                                Some(model_id),
                                format!("binding {label}: wire value \"\" is empty"),
                            ));
                        }
                        let target =
                            target
                                .as_str()
                                .filter(|name| !name.is_empty())
                                .ok_or_else(|| {
                                    invalid(
                                        Some(model_id),
                                        format!("binding {label}: {wire} must name a class"),
                                    )
                                })?;
                        cases.insert(wire.clone(), target.to_owned());
                    }
                    by_rule.insert(key.clone(), cases);
                }
                by_format.insert(format.clone(), by_rule);
            }
            entries.insert(model_id.clone(), by_format);
        }
        Ok(Self { entries })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn cases(
        &self,
        model_id: &str,
        format: &str,
        rule_key: &str,
    ) -> Option<&PolymorphicRuleTable> {
        self.lookup(model_id, format, rule_key)
            .map(|(_, cases)| cases)
    }

    /// A derived format reads its json/yaml twin, exactly like Ruby.
    fn lookup<'a>(&'a self, model_id: &str, format: &str, rule_key: &str) -> PolymorphicLookup<'a> {
        let formats = self.entries.get(model_id)?;
        let mut candidates = vec![format.to_owned()];
        if DERIVED_FORMATS.contains(&format) {
            candidates.extend(["json".to_owned(), "yaml".to_owned()]);
        }
        for candidate in candidates {
            if let Some(cases) = formats
                .get(&candidate)
                .and_then(|rules| rules.get(rule_key))
            {
                let slot = (model_id.to_owned(), candidate, rule_key.to_owned());
                return Some((slot, cases));
            }
        }
        None
    }

    pub fn key(&self, model_id: &str, format: &str, rule_key: &str) -> bool {
        self.lookup(model_id, format, rule_key).is_some()
    }

    pub fn reject_unused(&self, used: &BTreeSet<(String, String, String)>) -> ContractResult<()> {
        for (model_id, formats) in &self.entries {
            for (format, rules) in formats {
                for key in rules.keys() {
                    if !used.contains(&(model_id.clone(), format.clone(), key.clone())) {
                        return Err(invalid(
                            Some(model_id),
                            format!(
                                "polymorphic binding {format}/{key} matched no dynamic class map of an exported model"
                            ),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// Resolve a case target into the model ID space of a declaration
    /// register: a bare class path takes the register of the declaring model;
    /// an explicit `Model@register` stays verbatim.
    fn target_model_id(target: &str, register: &str) -> String {
        if target.contains('@') {
            target.to_owned()
        } else {
            format!("{target}@{register}")
        }
    }

    /// Apply the polymorphic binding gates to a declaration draft tree.
    ///
    /// * A rule whose discriminator carries `cases: {}` is a dynamic class map:
    ///   a binding is required and fills the cases; without one the rule is
    ///   refused as `unsupported_mapping` naming the dynamic map.
    /// * A rule whose discriminator already carries finite cases is a static
    ///   class map: a binding that targets it is refused as `invalid_document`.
    /// * Bindings that match nothing are refused by name after the walk.
    pub fn apply_to_tree(&self, tree: &mut Node) -> ContractResult<()> {
        let mut used: BTreeSet<(String, String, String)> = BTreeSet::new();
        let model_ids_by_register: BTreeMap<String, BTreeSet<String>> = tree
            .get("models")
            .and_then(Node::object)
            .map(|models| {
                let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
                for (id, doc) in models {
                    if let Some(register) = doc.get("register").and_then(Node::string) {
                        map.entry(register.to_owned())
                            .or_default()
                            .insert(id.clone());
                    }
                }
                map
            })
            .unwrap_or_default();
        let Some(models) = tree.get_mut("models").and_then(Node::object_mut) else {
            return self.reject_unused(&used);
        };
        for (model_id, doc) in models.iter_mut() {
            let register = doc
                .get("register")
                .and_then(Node::string)
                .unwrap_or("default")
                .to_owned();
            let Some(mappings) = doc.get_mut("mappings").and_then(Node::object_mut) else {
                continue;
            };
            for (format, mapping) in mappings.iter_mut() {
                let Some(rules) = mapping.get_mut("rules").and_then(Node::array_mut) else {
                    continue;
                };
                for rule in rules.iter_mut() {
                    let rule_key = rule
                        .get("key")
                        .or_else(|| rule.get("name"))
                        .and_then(Node::array)
                        .and_then(|names| names.first())
                        .and_then(Node::string)
                        .unwrap_or("")
                        .to_owned();
                    let Some(discriminator) = rule.get_mut("discriminator") else {
                        continue;
                    };
                    let cases_empty = discriminator
                        .get("cases")
                        .and_then(Node::object)
                        .is_none_or(|cases| cases.is_empty());
                    if cases_empty {
                        let Some((slot, cases)) = self
                            .lookup(model_id, format, &rule_key)
                            .map(|(slot, cases)| (slot, cases.clone()))
                        else {
                            return Err(error(
                                ErrorReason::UnsupportedMapping,
                                Some(model_id),
                                format!(
                                    "rule {rule_key} ({format}): the polymorphic class map is dynamic (a default Proc), so its cases are not a finite declaration; supply polymorphic_bindings"
                                ),
                            ));
                        };
                        used.insert(slot);
                        let mut table: Vec<(String, Node)> = Vec::new();
                        for (wire, target) in &cases {
                            let target_id = Self::target_model_id(target, &register);
                            if !model_ids_by_register
                                .get(&register)
                                .is_some_and(|ids| ids.contains(&target_id))
                            {
                                return Err(error(
                                    ErrorReason::DanglingReference,
                                    Some(model_id),
                                    format!("case {wire} targets {target_id}"),
                                ));
                            }
                            table.push((wire.clone(), Node::String(target_id)));
                        }
                        if let Some(Node::Object(entries)) = discriminator.get_mut("cases") {
                            entries.clear();
                            entries.extend(table);
                        }
                    } else if self.key(model_id, format, &rule_key) {
                        return Err(invalid(
                            Some(model_id),
                            format!(
                                "rule {rule_key}: a polymorphic binding targets a static class map; bindings replace only dynamic (default Proc) maps"
                            ),
                        ));
                    }
                }
            }
        }
        self.reject_unused(&used)
    }
}

/// Convenience: validate both binding tables and apply them to a parsed
/// declaration tree before validation.
pub fn apply_bindings(
    tree: &mut Node,
    default_bindings: &DefaultBindings,
    polymorphic_bindings: &PolymorphicBindings,
) -> ContractResult<()> {
    let mut used = BTreeSet::new();
    if !default_bindings.is_empty() {
        default_bindings.apply_to_tree(tree, &mut used)?;
    }
    if !polymorphic_bindings.is_empty() {
        polymorphic_bindings.apply_to_tree(tree)?;
    }
    Ok(())
}

/// Parse a value-shaped binding constant as a neutral document value for
/// default application. Exact numbers keep their lexical spelling.
pub fn binding_constant(value: &serde_json::Value) -> ContractResult<crate::value::Value> {
    crate::value::Value::parse_json(&value.to_string())
        .map_err(|e| error(ErrorReason::InvalidDocument, None, e.to_string()))
}

/// The direction of one declared serialization hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HookDirection {
    /// `from` — a read hook `(model, value)`.
    Read,
    /// `to` — a write hook `(model, document)`.
    Write,
}

/// Ruby's reserved one-direction stub prefix (`HandwrittenSerialization`).
pub const ABSENT_PREFIX: &str = "__lml_absent_";

/// One named hook slot declared by a model's key-value rules.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SerializationHook {
    pub name: String,
    pub direction: HookDirection,
}

/// The install seam for `Klass.implement_serialization(name)`: named hook
/// slots exist from the declaration, and every slot fails with an explicit
/// `custom_serialization` contract error until a hand-written implementation
/// is installed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SerializationHooks {
    slots: BTreeMap<String, HookDirection>,
    installed: BTreeSet<String>,
}

impl SerializationHooks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn declare(&mut self, hook: SerializationHook) {
        self.slots.insert(hook.name, hook.direction);
    }

    pub fn from_hooks<'a>(hooks: impl IntoIterator<Item = &'a SerializationHook>) -> Self {
        let mut registry = Self::new();
        for hook in hooks {
            registry.declare(hook.clone());
        }
        registry
    }

    pub fn slots(&self) -> &BTreeMap<String, HookDirection> {
        &self.slots
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.slots.keys().map(String::as_str)
    }

    pub fn direction(&self, name: &str) -> Option<HookDirection> {
        self.slots.get(name).copied()
    }

    /// Mirror `implement_serialization(name)`: refuse a name the model did not
    /// declare (or the reserved absent-direction prefix) by name.
    pub fn install(&mut self, name: &str) -> ContractResult<()> {
        if name.starts_with(ABSENT_PREFIX) || !self.slots.contains_key(name) {
            return Err(error(
                ErrorReason::CustomSerialization,
                None,
                format!("{name} is not a serialization hook of this model"),
            ));
        }
        self.installed.insert(name.to_owned());
        Ok(())
    }

    /// The explicit hook-slot call: returns `custom_serialization` until a
    /// hand-written implementation has been installed for `name`.
    pub fn custom_serialization(&self, name: &str) -> ContractResult<()> {
        let direction = match self.direction(name) {
            Some(direction) => direction,
            None => {
                return Err(error(
                    ErrorReason::CustomSerialization,
                    None,
                    format!("{name} is not a serialization hook of this model"),
                ))
            }
        };
        if self.installed.contains(name) {
            return Ok(());
        }
        let word = match direction {
            HookDirection::Read => "read",
            HookDirection::Write => "write",
        };
        Err(error(
            ErrorReason::CustomSerialization,
            None,
            format!(
                "the hand-written {word} hook {name} is not implemented; install it with implement_serialization"
            ),
        ))
    }

    pub fn is_installed(&self, name: &str) -> bool {
        self.installed.contains(name)
    }
}
