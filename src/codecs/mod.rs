//! Compile per-model JSON transformations into Rust functions. Generated models
//! remain static types; JSON values below are transient codec buffers only.
#[allow(dead_code)]
pub mod lml;
#[allow(dead_code)]
pub mod rdf;
#[cfg(feature = "yaml")]
pub mod yaml;
use crate::contracts::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
#[derive(Default)]
pub struct RustJsonEmitter;
fn fail(id: &str, field: &str, detail: &str) -> Box<ContractError> {
    Box::new(ContractError {
        reason: ErrorReason::UnsupportedMapping,
        model_id: Some(id.into()),
        attribute: (!field.is_empty()).then(|| field.into()),
        format: Some("json".into()),
        rule: None,
        location: format!(
            "/models/{}/mappings/json",
            id.replace('~', "~0").replace('/', "~1")
        ),
        klass: None,
        detail: Some(detail.into()),
    })
}
fn q(s: &str) -> String {
    format!("{s:?}")
}

fn target(a: &Attribute) -> Option<&str> {
    a.reference.as_deref().or(match &a.value_type {
        TypeRef::Model { id } => Some(id.as_str()),
        _ => None,
    })
}
fn rules(model: &ModelDocument) -> Vec<KeyRule> {
    model
        .mappings
        .json
        .as_ref()
        .map(|m| m.rules.clone())
        .unwrap_or_else(|| {
            model
                .attributes
                .iter()
                .map(|a| KeyRule {
                    key: vec![a.name.clone()],
                    to: a.name.clone(),
                    render: None,
                    ..Default::default()
                })
                .collect()
        })
}
#[derive(Clone)]
enum Path {
    Key,
    Value,
    Members(Vec<String>),
}
struct KeyedMember<'a> {
    rule: &'a KeyRule,
    attribute: &'a Attribute,
    child: &'a ModelDocument,
    paths: BTreeMap<String, Path>,
}
struct Keyed<'a> {
    attribute: &'a Attribute,
    child: &'a ModelDocument,
    root: bool,
    paths: BTreeMap<String, Path>,
    /// Present when the keyed rules form a `when_attribute` partition
    /// (including a single keyed rule that declares when_attribute).
    members: Option<Vec<KeyedMember<'a>>>,
}
impl<'a> Keyed<'a> {
    fn members(&self) -> Option<&[KeyedMember<'a>]> {
        self.members.as_deref()
    }

    fn covers(&self, attribute: &str) -> bool {
        match &self.members {
            Some(members) => members
                .iter()
                .any(|member| member.attribute.name == attribute),
            None => self.attribute.name == attribute,
        }
    }
}
fn keyed_path_map(
    id: &str,
    attribute: &Attribute,
    descriptor: &BTreeMap<String, NeutralValue>,
    child: &ModelDocument,
) -> ContractResult<BTreeMap<String, Path>> {
    let mut paths = BTreeMap::new();
    for (member, spec) in descriptor {
        if !child.attributes.iter().any(|a| &a.name == member) {
            return Err(fail(
                id,
                member,
                "keyed descriptor names unknown child member",
            ));
        }
        let path = match spec {
            NeutralValue::String(s) if s == "key" => Path::Key,
            NeutralValue::String(s) if s == "value" => Path::Value,
            NeutralValue::String(s) => Path::Members(vec![s.clone()]),
            NeutralValue::Array(v) => Path::Members(
                v.iter()
                    .map(|v| {
                        if let NeutralValue::String(s) = v {
                            Ok(s.clone())
                        } else {
                            Err(fail(id, member, "path must contain strings"))
                        }
                    })
                    .collect::<ContractResult<_>>()?,
            ),
            _ => return Err(fail(id, member, "unsupported keyed path")),
        };
        if matches!(&path,Path::Members(v)if v.is_empty()||v.iter().any(String::is_empty)) {
            return Err(fail(id, member, "empty keyed path"));
        }
        paths.insert(member.clone(), path);
    }
    if paths.values().filter(|p| matches!(p, Path::Key)).count() != 1 {
        return Err(fail(
            id,
            &attribute.name,
            "keyed collection requires exactly one key member",
        ));
    }
    let paths_only: Vec<_> = paths
        .values()
        .filter_map(|p| match p {
            Path::Members(v) => Some(v.as_slice()),
            Path::Value => Some([].as_slice()),
            Path::Key => None,
        })
        .collect();
    for (i, a) in paths_only.iter().enumerate() {
        if paths_only[..i]
            .iter()
            .any(|b| a.starts_with(b) || b.starts_with(a))
        {
            return Err(fail(id, &a.join("/"), "overlapping keyed mapping paths"));
        }
    }
    Ok(paths)
}
fn build_keyed_member<'a>(
    id: &str,
    bundle: &'a Bundle,
    rule: &'a KeyRule,
    attribute: &'a Attribute,
    descriptor: &BTreeMap<String, NeutralValue>,
) -> ContractResult<KeyedMember<'a>> {
    if !matches!(attribute.collection, Collection::Bounded { .. }) {
        return Err(fail(
            id,
            &attribute.name,
            "keyed mappings require a collection attribute",
        ));
    }
    let Some(target) = target(attribute) else {
        return Err(fail(
            id,
            &attribute.name,
            "keyed mappings require a model-typed collection",
        ));
    };
    if rule.discriminator.is_some()
        || attribute.discriminator.is_some()
        || !attribute.scalar_members().is_empty()
    {
        return Err(fail(
            id,
            &attribute.name,
            "keyed discriminator or scalar-member collections need explicit bindings",
        ));
    }
    let child = bundle
        .models
        .get(target)
        .ok_or_else(|| fail(id, &attribute.name, "unknown collection model"))?;
    let paths = keyed_path_map(id, attribute, descriptor, child)?;
    Ok(KeyedMember {
        rule,
        attribute,
        child,
        paths,
    })
}
fn keyed<'a>(
    model: &'a ModelDocument,
    bundle: &'a Bundle,
    id: &str,
) -> ContractResult<Option<Keyed<'a>>> {
    let Some(mapping) = &model.mappings.json else {
        return Ok(None);
    };
    let declarations: Vec<(usize, &'a KeyRule)> = mapping
        .rules
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r.root_mappings.as_ref().is_some_and(|d| !d.is_empty())
                || r.child_mappings.as_ref().is_some_and(|d| !d.is_empty())
        })
        .collect();
    if !declarations.is_empty() {
        if mapping.root_mappings.is_some() || mapping.child_mappings.is_some() {
            return Err(fail(
                id,
                "",
                "conflicting rule and format keyed descriptors",
            ));
        }
        if declarations.len() > 1 {
            let any_partition = declarations
                .iter()
                .any(|(_, r)| r.is_partition() || !r.unmatched.is_drop());
            if !any_partition {
                return Err(fail(
                    id,
                    "",
                    "multiple keyed rule descriptors are not implemented",
                ));
            }
            let wire = declarations[0]
                .1
                .key
                .first()
                .cloned()
                .unwrap_or_else(|| declarations[0].1.to.clone());
            let mut members = Vec::with_capacity(declarations.len());
            for (rule_index, rule) in &declarations {
                if rule.root_mappings.as_ref().is_some_and(|d| !d.is_empty()) {
                    return Err(fail(
                        id,
                        &rule.to,
                        "root keyed mappings cannot share a wire key",
                    ));
                }
                if rule.key.first().cloned().unwrap_or_else(|| rule.to.clone()) != wire {
                    return Err(fail(
                        id,
                        &rule.to,
                        "keyed when_attribute partitions must share one wire key",
                    ));
                }
                let attribute = model
                    .attributes
                    .iter()
                    .find(|a| a.name == rule.to)
                    .ok_or_else(|| fail(id, &rule.to, "keyed rule names unknown attribute"))?;
                let descriptor = rule.child_mappings.as_ref().unwrap();
                let _ = rule_index;
                members.push(build_keyed_member(id, bundle, rule, attribute, descriptor)?);
            }
            for (index, rule) in mapping.rules.iter().enumerate() {
                let rule_wire = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
                if rule_wire != wire {
                    continue;
                }
                let is_keyed = declarations.iter().any(|(i, _)| *i == index);
                if !is_keyed {
                    return Err(fail(
                        id,
                        &rule.to,
                        "keyed when_attribute partitions cannot mix with item rules",
                    ));
                }
            }
            let first = &members[0];
            return Ok(Some(Keyed {
                attribute: first.attribute,
                child: first.child,
                root: false,
                paths: first.paths.clone(),
                members: Some(members),
            }));
        }
        let (rule_index, rule) = declarations[0];
        let (root, descriptor) = match (
            rule.root_mappings.as_ref().filter(|d| !d.is_empty()),
            rule.child_mappings.as_ref().filter(|d| !d.is_empty()),
        ) {
            (Some(d), None) => (true, d),
            (None, Some(d)) => (false, d),
            _ => return Err(fail(id, "", "root and child descriptors cannot both apply")),
        };
        if root && mapping.rules.len() != 1 {
            return Err(fail(
                id,
                "",
                "keyed descriptor needs one unambiguous mapped model collection",
            ));
        }
        if root && model.ordered_content.is_some() {
            return Err(fail(
                id,
                "__lml_content",
                "root keyed mapping cannot envelope ordered-content metadata",
            ));
        }
        let attribute = model
            .attributes
            .iter()
            .find(|a| a.name == rule.to)
            .ok_or_else(|| {
                fail(
                    id,
                    "",
                    "keyed descriptor needs one unambiguous mapped model collection",
                )
            })?;
        let _ = rule_index;
        let member = build_keyed_member(id, bundle, rule, attribute, descriptor)?;
        if rule.is_partition() || !rule.unmatched.is_drop() {
            let paths = member.paths.clone();
            return Ok(Some(Keyed {
                attribute: member.attribute,
                child: member.child,
                root,
                paths,
                members: Some(vec![member]),
            }));
        }
        return Ok(Some(Keyed {
            attribute: member.attribute,
            child: member.child,
            root,
            paths: member.paths,
            members: None,
        }));
    }
    let (roots, children) = (&mapping.root_mappings, &mapping.child_mappings);
    let (root, descriptor) = match (roots, children) {
        (None, None) => return Ok(None),
        (Some(d), None) if !d.is_empty() => (true, d),
        (None, Some(d)) if !d.is_empty() => (false, d),
        _ => return Ok(None),
    };
    let candidates: Vec<_> = model
        .attributes
        .iter()
        .filter(|a| {
            matches!(a.collection, Collection::Bounded { .. })
                && target(a).is_some()
                && mapping.rules.iter().any(|r| r.to == a.name)
        })
        .collect();
    if candidates.len() != 1 || (root && mapping.rules.len() != 1) {
        return Err(fail(
            id,
            "",
            "keyed descriptor needs one unambiguous mapped model collection",
        ));
    }
    if root && model.ordered_content.is_some() {
        return Err(fail(
            id,
            "__lml_content",
            "root keyed mapping cannot envelope ordered-content metadata",
        ));
    }
    let attribute = candidates[0];
    let (rule_index, rule) = mapping
        .rules
        .iter()
        .enumerate()
        .find(|(_, r)| r.to == attribute.name)
        .ok_or_else(|| fail(id, &attribute.name, "keyed rule is missing"))?;
    let _ = rule_index;
    let member = build_keyed_member(id, bundle, rule, attribute, descriptor)?;
    if rule.is_partition() || !rule.unmatched.is_drop() {
        let paths = member.paths.clone();
        return Ok(Some(Keyed {
            attribute: member.attribute,
            child: member.child,
            root,
            paths,
            members: Some(vec![member]),
        }));
    }
    Ok(Some(Keyed {
        attribute: member.attribute,
        child: member.child,
        root,
        paths: member.paths,
        members: None,
    }))
}
/// A rule with no declared attribute: handled entirely by handwritten hooks.
fn hook_only(rule: &KeyRule) -> bool {
    rule.to.is_empty()
}
/// The attribute-backed direction is skipped when a handwritten hook owns it.
fn read_by_hook(rule: &KeyRule) -> bool {
    rule.custom.as_ref().is_some_and(|c| c.from.is_some()) || hook_only(rule)
}
fn write_by_hook(rule: &KeyRule) -> bool {
    rule.custom.as_ref().is_some_and(|c| c.to.is_some()) || hook_only(rule)
}
pub(crate) const RUST_KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "gen",
];
/// Hook method names of one model, in rule order: (name, is_read, wire key).
fn hook_methods(rules: &[KeyRule]) -> Vec<(String, bool, String)> {
    let mut out: Vec<(String, bool, String)> = Vec::new();
    for rule in rules {
        let Some(custom) = &rule.custom else { continue };
        for (name, read) in [(&custom.from, true), (&custom.to, false)] {
            if let Some(name) = name {
                if !out.iter().any(|(n, _, _)| n == name) {
                    out.push((
                        name.clone(),
                        read,
                        rule.key.first().cloned().unwrap_or_default(),
                    ));
                }
            }
        }
    }
    out
}
/// Group rule indices by the shared primary wire key of `when_attribute`
/// partitions (plain rules on the key join the group). Empty when no rule
/// declares `when_attribute`.
fn partition_groups(rules: &[KeyRule]) -> BTreeMap<String, Vec<usize>> {
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for rule in rules
        .iter()
        .filter(|rule| !rule.when_attribute().is_empty())
    {
        let wire = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
        groups.entry(wire).or_default();
    }
    if groups.is_empty() {
        return groups;
    }
    for (index, rule) in rules.iter().enumerate() {
        let wire = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
        if let Some(members) = groups.get_mut(&wire) {
            members.push(index);
        }
    }
    groups
}

/// The generated `&[(name, value)]` literal for a rule's discriminator pairs.
fn when_pairs_literal(rule: &KeyRule) -> String {
    format!(
        "&[{}]",
        rule.when_attribute()
            .iter()
            .map(|(name, value)| format!("({}, {})", q(name), q(value)))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Discriminator keys to strip from partition items before a nested model's
/// generated decoder runs: keys the child model does not map are ignored by
/// Ruby (complement residue) but would trip the strict unknown-key check.
fn partition_strip_keys(
    model: &ModelDocument,
    bundle: &Bundle,
    model_rules: &[KeyRule],
) -> BTreeMap<String, Vec<String>> {
    let groups = partition_groups(model_rules);
    let mut strip = BTreeMap::new();
    for members in groups.values() {
        let mut names: Vec<String> = Vec::new();
        for &index in members {
            for name in model_rules[index].when_attribute().keys() {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        for &index in members {
            let rule = &model_rules[index];
            let Some(attribute) = model
                .attributes
                .iter()
                .find(|attribute| attribute.name == rule.to)
            else {
                continue;
            };
            // A polymorphic partition extracts the discriminator itself and
            // re-inserts it into the child data after dispatch; stripping it
            // first would erase the class tag.
            if rule.discriminator.is_some() || attribute.discriminator.is_some() {
                continue;
            }
            let TypeRef::Model { id: target } = &attribute.value_type else {
                continue;
            };
            let Some(child) = bundle.models.get(target) else {
                continue;
            };
            let mapped: BTreeSet<String> = rules(child)
                .iter()
                .flat_map(|child_rule| child_rule.key.iter().cloned())
                .collect();
            let missing: Vec<String> = names
                .iter()
                .filter(|name| !mapped.contains(*name))
                .cloned()
                .collect();
            strip.insert(rule.to.clone(), missing);
        }
    }
    strip
}

fn aliases(model: &ModelDocument, id: &str) -> ContractResult<Vec<KeyRule>> {
    let rules = rules(model);
    let groups = partition_groups(&rules);
    if let Some((wire, members)) = groups.iter().find(|(_, members)| {
        members
            .iter()
            .any(|&index| rules[index].custom.is_some() || hook_only(&rules[index]))
    }) {
        let target = members
            .first()
            .map(|&index| rules[index].to.as_str())
            .unwrap_or(wire.as_str());
        return Err(fail(
            id,
            target,
            "when_attribute partitions cannot be combined with custom hooks",
        ));
    }
    let mut keys: BTreeMap<String, usize> = BTreeMap::new();
    let mut members = BTreeSet::new();
    for (index, rule) in rules.iter().enumerate() {
        if (rule.key.is_empty()
            && rule.root_mappings.is_none()
            && model
                .mappings
                .json
                .as_ref()
                .is_none_or(|m| m.root_mappings.is_none()))
            || !hook_only(rule)
                && (!members.insert(rule.to.clone())
                    || !model.attributes.iter().any(|a| a.name == rule.to))
            || hook_only(rule) && rule.custom.is_none()
        {
            return Err(fail(id, &rule.to, "invalid or duplicate mapped member"));
        }
        for (position, key) in rule.key.iter().enumerate() {
            if key.is_empty() {
                return Err(fail(id, &rule.to, "ambiguous wire alias"));
            }
            if let Some(&owner) = keys.get(key) {
                let wire = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
                let grouped = position == 0
                    && owner != index
                    && groups
                        .get(&wire)
                        .is_some_and(|group| group.contains(&index) && group.contains(&owner));
                if !grouped {
                    return Err(fail(id, &rule.to, "ambiguous wire alias"));
                }
            } else {
                keys.insert(key.clone(), index);
            }
        }
    }
    Ok(rules)
}
fn scalar_base(a: &Attribute, bundle: &Bundle, bindings: &TypeBindings) -> Option<BuiltinType> {
    if a.discriminator.is_some() {
        return None;
    }
    match &a.value_type {
        TypeRef::Builtin { name } => Some(name.clone()),
        TypeRef::Value { id } if !bindings.contains_key(id) => {
            bundle.value_types.get(id).map(|spec| spec.base.clone())
        }
        _ => None,
    }
}

fn is_text_coercible(base: &BuiltinType) -> bool {
    matches!(
        base,
        BuiltinType::String
            | BuiltinType::Token
            | BuiltinType::Uri
            | BuiltinType::UriReference
            | BuiltinType::Email
            | BuiltinType::EmailAddress
            | BuiltinType::Hostname
            | BuiltinType::Ip
            | BuiltinType::IpV4Address
            | BuiltinType::IpV6Address
            | BuiltinType::Uuid
            | BuiltinType::Base64Binary
            | BuiltinType::HexBinary
            | BuiltinType::IdRefs
            | BuiltinType::NmTokens
            | BuiltinType::GYear
            | BuiltinType::GYearMonth
            | BuiltinType::GMonth
            | BuiltinType::GMonthDay
            | BuiltinType::GDay
            | BuiltinType::Date
            | BuiltinType::Time
            | BuiltinType::DateTime
            | BuiltinType::DateWithTimezone
            | BuiltinType::DateTimeWithTimezone
            | BuiltinType::TimeWithoutDate
            | BuiltinType::Duration
            | BuiltinType::DayTimeDuration
            | BuiltinType::YearMonthDuration
    )
}

/// How a nested model is called from a parent model's generated body.
/// Non-hooked bundles keep the plain `encode_*`/`decode_*` helpers; a bundle
/// with hooks threads the hook context through `*_json_with_hooks`.
fn nested_call(direction: &str, name: &str, hooked: bool) -> String {
    if hooked {
        format!("{direction}_{name}_json_with_hooks")
    } else {
        format!("{direction}_{name}")
    }
}

#[allow(clippy::too_many_arguments)]
fn transformed(
    out: &mut String,
    a: &Attribute,
    id: &str,
    names: &BTreeMap<String, String>,
    encode: bool,
    hooked: bool,
    bundle: &Bundle,
    bindings: &TypeBindings,
    flavor: KeyFlavor,
) -> ContractResult<()> {
    let direction = if encode { "encode" } else { "decode" };
    let profile = if hooked { ", cx, ruby" } else { ", ruby" };
    // The local `v` is one typed member value, never stored on a generated model.
    if let Some(d) = &a.discriminator {
        // A missing tag reads (and writes) as the declared base type, with the
        // tag left absent: Ruby and the TS target do the same.
        let base = target(a)
            .and_then(|t| names.get(t))
            .ok_or_else(|| fail(id, &a.name, "unknown discriminator base"))?;
        let base_call = nested_call(direction, base, hooked);
        // Wire keys and generated-model member names differ when the case
        // model maps the discriminator wire key onto a renamed attribute
        // (`map "model", to: :model_type`): the wire side uses the wire key,
        // the decoded model data carries the attribute name.
        let tag_field = crate::generator::discriminator_tag_key(bundle, target(a), d);
        let remove_key = if encode { &tag_field } else { &d.attribute };
        let insert_key = if encode { &d.attribute } else { &tag_field };
        let mut dispatch = String::new();
        writeln!(dispatch,"let mut payload=object(v,{})?; let tag=match payload.remove({}) {{ None=>None, Some(t)=>Some(t.as_str().map(str::to_owned).ok_or_else(||failure(ErrorReason::UnknownDiscriminator,{}, {}, \"/input\", \"non-string discriminator\"))?) }}; let payload=Value::Object(payload); match tag {{ None=>{{ v={base_call}(payload{profile})?; }} Some(tag)=>{{ v=match tag.as_str() {{",q(id),q(remove_key),q(id),q(&a.name)).unwrap();
        for (tag, target) in &d.cases {
            let name = names
                .get(target)
                .ok_or_else(|| fail(id, &a.name, "unknown discriminator target"))?;
            let call = nested_call(direction, name, hooked);
            writeln!(dispatch, "{} => {call}(payload{profile})?,", q(tag)).unwrap();
        }
        writeln!(dispatch,"_=>return Err(failure(ErrorReason::UnknownDiscriminator,{}, {}, \"/input\", \"unknown discriminator\")), }}; v.as_object_mut().ok_or_else(||failure(ErrorReason::InvalidDocument,{}, {}, \"/input\", \"invalid discriminator payload\"))?.insert({}.into(),Value::String(tag)); }} }}",q(id),q(&a.name),q(id),q(&a.name),q(insert_key)).unwrap();
        if a.scalar_members().is_empty() {
            out.push_str(&dispatch);
        } else {
            let scalar = scalar_member_code(a, id, encode, bundle, bindings, flavor)?;
            out.push_str("if v.is_object() {\n");
            out.push_str(&dispatch);
            out.push_str("} else {\n");
            out.push_str(&scalar);
            out.push_str("}\n");
        }
    } else if let Some(target) = target(a) {
        let name = names
            .get(target)
            .ok_or_else(|| fail(id, &a.name, "unknown model reference"))?;
        let call = nested_call(direction, name, hooked);
        if a.scalar_members().is_empty() {
            writeln!(out, "v={call}(v{profile})?;").unwrap();
        } else {
            let scalar = scalar_member_code(a, id, encode, bundle, bindings, flavor)?;
            out.push_str("if v.is_object() {\n");
            writeln!(out, "v={call}(v{profile})?;").unwrap();
            out.push_str("} else {\n");
            out.push_str(&scalar);
            out.push_str("}\n");
        }
    } else if matches!(a.value_type, TypeRef::Union { .. }) {
        if encode {
            writeln!(
                out,
                "if !ruby {{ if let Value::Number(n)=&v {{ v=Value::String(n.to_string()); }} }}"
            )
            .unwrap();
        }
    } else if let Some(base) = scalar_base(a, bundle, bindings) {
        emit_scalar_transform(out, a, &base, id, encode, flavor);
    }
    Ok(())
}

/// Generated transform code for the single scalar member of a polymorphic
/// model attribute, selected when the wire item is not a model object.
fn scalar_member_code(
    a: &Attribute,
    id: &str,
    encode: bool,
    bundle: &Bundle,
    bindings: &TypeBindings,
    flavor: KeyFlavor,
) -> ContractResult<String> {
    let member = a
        .scalar_members()
        .first()
        .ok_or_else(|| fail(id, &a.name, "scalar member row carries no scalar type"))?;
    let mut scalar_attr = a.clone();
    scalar_attr.value_type = member.clone();
    scalar_attr.collection = Collection::Scalar(ScalarCollection);
    scalar_attr.discriminator = None;
    scalar_attr.scalar_members = None;
    let base = match scalar_base(&scalar_attr, bundle, bindings) {
        Some(base) => base,
        // A bound custom value type carries its own codec contract, like a
        // bound scalar attribute.
        None => return Ok(String::new()),
    };
    let mut out = String::new();
    emit_scalar_transform(&mut out, &scalar_attr, &base, id, encode, flavor);
    Ok(out)
}

fn emit_scalar_transform(
    out: &mut String,
    a: &Attribute,
    base: &BuiltinType,
    id: &str,
    encode: bool,
    flavor: KeyFlavor,
) {
    let (qi, qn) = (q(id), q(&a.name));
    if !encode && matches!(a.collection, Collection::Scalar(_)) {
        // Ruby's attribute cast treats an Array as a collection value for
        // every scalar type; model validation then raises
        // CollectionTrueMissingError because the attribute is not
        // collection: true.
        writeln!(out, "if ruby && v.is_array() {{ return Err(failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", \"collection value for a scalar attribute: Ruby stores an Array and validate raises CollectionTrueMissingError\")); }}").unwrap();
    }
    let structured = |out: &mut String| {
        writeln!(out, "if ruby && v.is_object() {{ return Err(failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", \"refused clause type.scalar.structured-passthrough: Ruby native value types keep Hash documents verbatim (lutaml#1114); a typed Rust scalar cannot hold it\")); }}").unwrap();
    };
    let exact = match base {
        name if name.is_integer() => Some("ExactInteger"),
        BuiltinType::Decimal | BuiltinType::Rational => Some("ExactDecimal"),
        BuiltinType::Float => Some("PortableFloat"),
        _ => None,
    };
    let exact_check = |out: &mut String| {
        if let Some(exact) = exact {
            writeln!(out,"let lexical=v.as_str().ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", \"exact value requires string (portable-exact-json-v1 requires exact values as strings; numeric JSON is ruby-native-v1 and is not accepted)\"))?; super::values::{exact}::parse(lexical).map_err(|e|failure(e.reason.clone(),{qi}, {qn}, \"/input\",e.to_string()))?;").unwrap();
        }
    };
    match base {
        name if name.is_integer() => {
            if encode {
                writeln!(out,"if ruby {{ let text=v.as_str().ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"exact value requires string\"))?; let canonical=lutaml_rs::values::facets::ruby_integer_encode_text(text).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"invalid integer value\"))?; v=serde_json::from_str::<Value>(&canonical).map_err(|e|failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", e))?; }}").unwrap();
                out.push_str("if !ruby {\n");
                exact_check(out);
                out.push_str("}\n");
            } else {
                structured(out);
                writeln!(out,"if ruby {{ v=match lutaml_rs::values::facets::ruby_integer_native(&v) {{ Ok(Some(text))=>Value::String(text), Ok(None)=>Value::Null, Err(detail)=>return Err(failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", detail)) }}; }} else {{").unwrap();
                exact_check(out);
                out.push_str("}\n");
            }
        }
        BuiltinType::Decimal | BuiltinType::Rational => {
            if encode {
                if flavor.toml() {
                    if matches!(base, BuiltinType::Rational) {
                        // Ruby toml_rb raises "Cannot dump Rational to TOML":
                        // Rational has no TOML scalar form.
                        writeln!(out,"if ruby {{ return Err(failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"refused clause type.decimal.toml-emit: cannot dump Rational\")); }}").unwrap();
                    } else {
                        // Ruby toml_rb emits a finite BigDecimal#inspect lexeme
                        // (0.15e1) verbatim and refuses non-finite specials with
                        // "Cannot dump BigDecimal to TOML".
                        writeln!(out,"if ruby {{ let text=v.as_str().ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"exact value requires string\"))?; let spelled=lutaml_rs::values::facets::ruby_bigdecimal_toml_lexeme(text).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"refused clause type.decimal.toml-emit: cannot dump BigDecimal\"))?; v=serde_json::from_str::<Value>(&spelled).map_err(|e|failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", e))?; }}").unwrap();
                    }
                } else if flavor.lml() && matches!(a.collection, Collection::Scalar(_)) {
                    // Ruby's LML formatter emits BigDecimal#to_s unquoted (it is
                    // Numeric); lml_number_scalar keeps the leading-zero
                    // scientific spelling that Float#to_s never produces.
                    writeln!(out,"if ruby {{ let text=v.as_str().ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"exact value requires string\"))?; let fixed=lutaml_rs::values::facets::decimal_f_spelling(text).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"invalid decimal value\"))?; let spelled=lutaml_rs::values::facets::ruby_bigdecimal_to_s(&fixed).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"invalid decimal value\"))?; v=serde_json::from_str::<Value>(&spelled).unwrap_or(Value::String(spelled)); }}").unwrap();
                } else {
                    writeln!(out,"if ruby {{ let text=v.as_str().ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"exact value requires string\"))?; let fixed=lutaml_rs::values::facets::decimal_f_spelling(text).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"invalid decimal value\"))?; let spelled=if RUBY_JSON_FORMAT {{ lutaml_rs::values::facets::ruby_bigdecimal_to_s(&fixed).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"invalid decimal value\"))? }} else {{ fixed }}; v=Value::String(spelled); }}").unwrap();
                }
                out.push_str("if !ruby {\n");
                exact_check(out);
                out.push_str("}\n");
            } else {
                writeln!(out,"if ruby {{ v=match lutaml_rs::values::facets::ruby_decimal_value(&v) {{ Some(text)=>Value::String(text), None=>Value::Null }}; }} else {{").unwrap();
                exact_check(out);
                out.push_str("}\n");
            }
        }
        BuiltinType::Float => {
            if encode {
                if flavor.lml() {
                    // Ruby's LML formatter expands Float#to_s exponent forms
                    // into plain decimals preserving its `.0` mantissa digit.
                    writeln!(out,"if ruby {{ let text=v.as_str().ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"exact value requires string\"))?; let float=text.parse::<f64>().ok().filter(|n| n.is_finite()).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"invalid float value\"))?; let spelled=lutaml_rs::values::facets::ruby_float_to_s(float); v=serde_json::from_str::<Value>(&spelled).map_err(|e|failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", e))?; }}").unwrap();
                } else {
                    writeln!(out, "if ruby {{ v=ruby_number(v,true,true,{qi},{qn})?; }}").unwrap();
                }
                out.push_str("if !ruby {\n");
                exact_check(out);
                out.push_str("}\n");
            } else {
                structured(out);
                writeln!(out,"if ruby {{ match &v {{ Value::Number(_) | Value::String(_) => {{ v=Value::String(lutaml_rs::values::facets::ruby_float_wire_value(&v).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", \"refused clause type.float.non-finite: float value has no finite portable wire form\"))?); }}, _ => return Err(failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", \"float cast requires a number or string\")), }} }} else {{").unwrap();
                exact_check(out);
                out.push_str("}\n");
            }
        }
        BuiltinType::Boolean => {
            if !encode {
                writeln!(out,"if ruby {{ v=Value::Bool(lutaml_rs::values::facets::ruby_boolean_value(&v).map_err(|detail| failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", detail))?); }}").unwrap();
            }
        }
        BuiltinType::Symbol => {
            if encode {
                if flavor.lml() {
                    writeln!(out,"if ruby {{ let text=v.as_str().ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"symbol requires a string value\"))?; let name=lutaml_rs::values::facets::ruby_symbol_name(text).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"empty symbol\"))?; v=Value::String(name); }}").unwrap();
                } else {
                    writeln!(out,"if ruby {{ let text=v.as_str().ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"symbol requires a string value\"))?; let name=lutaml_rs::values::facets::ruby_symbol_name(text).ok_or_else(||failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/output\", \"empty symbol\"))?; v=Value::String(lutaml_rs::values::facets::ruby_symbol_wire(&name)); }}").unwrap();
                }
            } else {
                structured(out);
                writeln!(out,"if ruby {{ v=match &v {{ Value::String(text) => match lutaml_rs::values::facets::ruby_symbol_name(text) {{ Some(name)=>Value::String(name), None=>Value::Null }}, other => {{ let text=lutaml_rs::values::facets::ruby_to_s(other); match lutaml_rs::values::facets::ruby_symbol_name(&text) {{ Some(name)=>Value::String(name), None=>Value::Null }} }} }}; }}").unwrap();
            }
        }
        BuiltinType::Date
        | BuiltinType::DateWithTimezone
        | BuiltinType::DateTime
        | BuiltinType::DateTimeWithTimezone
        | BuiltinType::Time
        | BuiltinType::TimeWithoutDate => {
            if !encode {
                let variant = match base {
                    BuiltinType::Date => "Date",
                    BuiltinType::DateWithTimezone => "DateWithTimezone",
                    BuiltinType::DateTime => "DateTime",
                    BuiltinType::DateTimeWithTimezone => "DateTimeWithTimezone",
                    BuiltinType::Time => "Time",
                    _ => "TimeWithoutDate",
                };
                let integer_time = if variant == "Time" {
                    "if let Value::Number(number) = &v { let text = number.to_string(); if !text.contains('.') && !text.contains('e') && !text.contains('E') { return Err(failure(ErrorReason::InvalidDocument, {qi}, {qn}, \"/input\", \"host-date-dependent: Ruby Time.cast(Integer) fills the host date; not portable\")); } }"
                            .replace("{qi}", &qi)
                            .replace("{qn}", &qn)
                } else {
                    String::new()
                };
                writeln!(out,"if ruby && !v.is_null() {{ {integer_time} let __lml_was_string = matches!(&v, Value::String(_)); let __lml_text = match &v {{ Value::String(text) => text.clone(), other => lutaml_rs::values::facets::ruby_to_s(other) }}; match lutaml_rs::values::lexical::ruby_temporal_cast(&lutaml_rs::contracts::BuiltinType::{variant}, &__lml_text) {{ Some(lutaml_rs::values::lexical::RubyCast::Text(canonical)) => {{ if !__lml_was_string {{ v = Value::String(canonical); }} }}, Some(lutaml_rs::values::lexical::RubyCast::Nil) => v = Value::Null, Some(lutaml_rs::values::lexical::RubyCast::HostDependent(detail)) => return Err(failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", detail)), None => {{}} }} }}").unwrap();
            } else if !matches!(
                a.value_type,
                TypeRef::Builtin {
                    name: BuiltinType::String
                }
            ) {
                writeln!(out,"if ruby && RUBY_JSON_TEXT && !v.is_null() {{ if let Value::String(text)=&v {{ if let Ok(parsed)=serde_json::from_str::<Value>(text) {{ v=parsed; }} }} }}").unwrap();
            }
        }
        BuiltinType::Hash => {
            if !encode {
                writeln!(out,"if ruby {{ let normalized=lutaml_rs::values::facets::ruby_hash_normalize(&v); if normalized.is_object() {{ v=normalized; }} else {{ return Err(failure(ErrorReason::InvalidDocument,{qi}, {qn}, \"/input\", \"refused clause type.hash.root-text: hash value normalizes to a bare String under Ruby text-node normalization; a typed NeutralHash cannot hold it\")); }} }}").unwrap();
            }
        }
        BuiltinType::String => {
            if !encode {
                structured(out);
                writeln!(out,"if ruby && !v.is_null() && !v.is_string() {{ v=Value::String(lutaml_rs::values::facets::ruby_to_s(&v)); }}").unwrap();
            } else if !matches!(
                a.value_type,
                TypeRef::Builtin {
                    name: BuiltinType::String
                }
            ) {
                // Ruby's JSON writer resolves the serialized text of a
                // wrapped Value subclass as JSON data when it is valid
                // JSON (lutaml#1394); the plain builtin string takes the
                // native fast path and stays text.
                writeln!(out,"if ruby && RUBY_JSON_TEXT && !v.is_null() {{ if let Value::String(text)=&v {{ if let Ok(parsed)=serde_json::from_str::<Value>(text) {{ v=parsed; }} }} }}").unwrap();
            }
        }
        other if is_text_coercible(other) => {
            if !encode {
                writeln!(out,"if ruby && !v.is_null() && !v.is_string() {{ v=Value::String(lutaml_rs::values::facets::ruby_to_s(&v)); }}").unwrap();
            } else if !matches!(
                a.value_type,
                TypeRef::Builtin {
                    name: BuiltinType::String
                }
            ) {
                // Ruby's JSON writer resolves the serialized text of a
                // wrapped Value subclass as JSON data when it is valid
                // JSON (lutaml#1394); the plain builtin string takes the
                // native fast path and stays text.
                writeln!(out,"if ruby && RUBY_JSON_TEXT && !v.is_null() {{ if let Value::String(text)=&v {{ if let Ok(parsed)=serde_json::from_str::<Value>(text) {{ v=parsed; }} }} }}").unwrap();
            }
        }
        _ => {}
    }
}
#[allow(clippy::too_many_arguments)]
fn member(
    out: &mut String,
    a: &Attribute,
    id: &str,
    names: &BTreeMap<String, String>,
    encode: bool,
    hooked: bool,
    bundle: &Bundle,
    bindings: &TypeBindings,
    flavor: KeyFlavor,
) -> ContractResult<()> {
    let needs_transform = a.discriminator.is_some()
        || target(a).is_some()
        || scalar_base(a, bundle, bindings).is_some_and(|base| {
            base.is_integer()
                || matches!(
                    base,
                    BuiltinType::Decimal
                        | BuiltinType::Rational
                        | BuiltinType::Float
                        | BuiltinType::Boolean
                        | BuiltinType::Symbol
                        | BuiltinType::Hash
                )
                || is_text_coercible(&base)
        })
        || (encode && matches!(a.value_type, TypeRef::Union { .. }));
    if !needs_transform {
        return Ok(());
    }
    let mut body = String::new();
    match a.collection {
        Collection::Scalar(_) => transformed(
            &mut body, a, id, names, encode, hooked, bundle, bindings, flavor,
        )?,
        Collection::Bounded { .. } => {
            if !encode && !a.scalar_members().is_empty() {
                // Ruby's collection cast wraps a lone non-array value: a bare
                // scalar member or model object is a one-item collection.
                body.push_str("if !v.is_array() { v=Value::Array(vec![v]); }\n");
            }
            writeln!(body,"let array=v.as_array_mut().ok_or_else(||failure(ErrorReason::InvalidDocument,{}, {}, \"/input\", \"collection requires array\"))?; for slot in array {{ let mut v=slot.take();",q(id),q(&a.name)).unwrap();
            transformed(
                &mut body, a, id, names, encode, hooked, bundle, bindings, flavor,
            )?;
            body.push_str("*slot=v; }\n");
        }
    }
    if body.is_empty() {
        return Ok(());
    }
    out.push_str("if !v.is_null() {\n");
    out.push_str(&body);
    out.push_str("}\n");
    Ok(())
}
fn resolved(value: &RenderAction, affirmative: RenderAction) -> RenderAction {
    match value {
        RenderAction::Absent | RenderAction::Boolean(false) => RenderAction::Omit,
        RenderAction::Boolean(true) => affirmative,
        v => v.clone(),
    }
}
fn check_rule(rule: &KeyRule, id: &str, toml: bool) -> ContractResult<()> {
    if rule.namespace != Namespace::Inherit
        || !matches!(rule.kind, XmlRuleKind::Unspecified)
        || rule.name.is_some()
        || rule.prefix.is_some()
        || rule.cdata.is_some()
        || rule.members.is_some()
        || rule.min.is_some()
        || rule.max.is_some()
        || rule.polymorphic_map.is_some()
    {
        return Err(fail(id, &rule.to, "unsupported JSON rule metadata"));
    }
    if let Some(policy) = &rule.render {
        // Ruby's v2 exporter writes `"as_empty"` for a kept empty value; the
        // RenderAction vocabulary has no dedicated variant, so it arrives as
        // Other and is accepted for the empty slot only.
        let empty_keep = matches!(
            &policy.empty,
            RenderAction::Other(name) if name == "as_empty" || name == "empty"
        );
        if !matches!(
            policy.default,
            RenderAction::Absent | RenderAction::Boolean(_)
        ) {
            return Err(fail(id, &rule.to, "unsupported render policy"));
        }
        for (is_empty, action) in [(false, &policy.nil), (true, &policy.empty)] {
            match action {
                // Ruby KeyValue::Mapping#validate! refuses :as_blank: key-value
                // mappings use :as_empty for explicit empty values. :blank
                // itself remains a valid empty-render action in the portable
                // policy vocabulary.
                RenderAction::AsBlank => {
                    return Err(fail(
                        id,
                        &rule.to,
                        ":as_blank is not supported for key-value mappings; use :as_empty to create explicit empty values",
                    ))
                }
                RenderAction::Other(_) if !(is_empty && empty_keep) => {
                    return Err(fail(id, &rule.to, "unsupported render policy"))
                }
                _ => {}
            }
        }
        if toml
            && (matches!(
                resolved(&policy.nil, RenderAction::Nil),
                RenderAction::Nil | RenderAction::AsNil
            ) || matches!(
                resolved(&policy.empty, RenderAction::Blank),
                RenderAction::Nil | RenderAction::AsNil
            ))
        {
            // Ruby KeyValue::Adapter::Toml::Mapping#validate!: TOML has no null.
            return Err(fail(
                id,
                &rule.to,
                "nil values are not supported in toml format",
            ));
        }
    }
    Ok(())
}
/// Whether `policy` emits a line that reads `applied` for this member.
fn reads_applied(rule: &KeyRule, a: &Attribute) -> bool {
    let renders_default = matches!(
        rule.render.as_ref().map(|p| &p.default),
        Some(RenderAction::Boolean(true))
    );
    !renders_default && matches!(a.default, DefaultValue::Present(_))
}
/// A value equal to its declared default is suppressed (`render default: false`) only when `apply_defaults`
/// supplied it: the model records that in `__lml_applied`, which `encode_*` reads as `applied`. A value the
/// caller provided (decoded, assigned or constructed) is always rendered, like Ruby's `using_default?`.
fn policy(out: &mut String, rule: &KeyRule, a: &Attribute) {
    let default = RenderPolicy {
        nil: RenderAction::Omit,
        empty: RenderAction::Omit,
        default: false.into(),
    };
    let p = rule.render.as_ref().unwrap_or(&default);
    if reads_applied(rule, a) {
        if let DefaultValue::Present(v) = &a.default {
            writeln!(out,"if applied.iter().any(|m|m=={}) && v==serde_json::from_str::<Value>({}).expect(\"generated literal\") {{ continue; }}",q(&a.name),q(&serde_json::to_string(&crate::generator::wire_default(a, v)).unwrap())).unwrap();
        }
    }
    let nil_action = resolved(&p.nil, RenderAction::Nil);
    let nil_converted_to_empty = matches!(nil_action, RenderAction::AsEmpty);
    if nil_converted_to_empty {
        // Ruby's create_value_element returns immediately for a nil value
        // converted to :empty, so render_empty never re-evaluates the
        // synthetic empty value.
        out.push_str("let mut __lml_nil_empty=false;\n");
    }
    match nil_action {
        RenderAction::Omit => out.push_str("if v.is_null(){continue;}\n"),
        RenderAction::AsEmpty => {
            let empty = if matches!(a.collection, Collection::Bounded { .. }) {
                "Value::Array(Vec::new())"
            } else {
                "Value::String(String::new())"
            };
            writeln!(out, "if v.is_null(){{v={empty};__lml_nil_empty=true;}}").unwrap();
        }
        RenderAction::Blank | RenderAction::AsBlank => {
            let blank = if matches!(a.collection, Collection::Bounded { .. }) {
                "Value::Array(Vec::new())"
            } else {
                "Value::String(String::new())"
            };
            writeln!(out, "if v.is_null(){{v={blank};}}").unwrap();
        }
        _ => {}
    }
    // A nested model that was set explicitly keeps `{}` even when it renders empty; one with nothing
    // set, or only applied defaults, is empty like any other container.
    let empty = if target(a).is_some() && matches!(a.collection, Collection::Scalar(_)) {
        "empty_model(&v)"
    } else {
        "empty(&v)"
    };
    let keep_converted = if nil_converted_to_empty {
        "!__lml_nil_empty && "
    } else {
        ""
    };
    match resolved(&p.empty, RenderAction::Blank) {
        RenderAction::Omit => writeln!(out, "if {keep_converted}{empty}{{continue;}}").unwrap(),
        RenderAction::Nil | RenderAction::AsNil => {
            writeln!(out, "if {keep_converted}{empty}{{v=Value::Null;}}").unwrap()
        }
        _ => {}
    }
}
impl JsonCodecEmitter for RustJsonEmitter {
    fn generate_json_codecs(
        &self,
        bundle: &Bundle,
        bindings: &TypeBindings,
    ) -> ContractResult<SourceMap> {
        RustJsonEmitter::generate_key_codecs(bundle, bindings, KeyFlavor::Json)
    }
}

/// The Ruby key-value format whose generated codec is being emitted.  The
/// scalar transforms are shared, but Ruby's per-format serializers differ:
/// JSON writes Symbol as `:name:`, BigDecimal as scientific `0.15e1`, and
/// Float through json 3.3.2 `fpconv_dtoa`; YAML writes BigDecimal as fixed
/// `to_s("F")`; TOML writes Boolean as the string `"true"`, writes finite
/// BigDecimal as its `BigDecimal#inspect` lexeme and refuses non-finite
/// BigDecimal and Rational; LML writes Symbol as its bare name and Float via
/// `Float#to_s`.
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum KeyFlavor {
    Json,
    Toml,
    Yaml,
    Lml,
}

#[allow(dead_code)]
impl KeyFlavor {
    fn toml(self) -> bool {
        matches!(self, Self::Toml)
    }
    fn yaml(self) -> bool {
        matches!(self, Self::Yaml)
    }
    fn lml(self) -> bool {
        matches!(self, Self::Lml)
    }
    /// BigDecimal#to_s (scientific) is the JSON/Hash/LML spelling; YAML and
    /// TOML use the fixed BigDecimal#to_s("F") spelling.
    fn ruby_json_format(self) -> bool {
        !matches!(self, Self::Toml | Self::Yaml)
    }
}

impl RustJsonEmitter {
    /// Generate the LML instance codec flavor of the shared key/value emitter.
    pub(crate) fn generate_lml_codecs(
        &self,
        bundle: &Bundle,
        bindings: &TypeBindings,
    ) -> ContractResult<SourceMap> {
        RustJsonEmitter::generate_key_codecs(bundle, bindings, KeyFlavor::Lml)
    }

    fn generate_key_codecs(
        bundle: &Bundle,
        bindings: &TypeBindings,
        flavor: KeyFlavor,
    ) -> ContractResult<SourceMap> {
        // Sharing the actual model emitter validation prevents a codec artifact that
        // claims successful support for a type the static model cannot represent.
        crate::generator::RustEmitter.generate_models(bundle, bindings)?;
        let mut hoisted = crate::generator::effective_discriminators(bundle)?;
        crate::generator::named_values::realize_named_enums(&mut hoisted, bindings)?;
        let bundle = &hoisted;
        if bindings
            .values()
            .any(|b| b.codec.is_some() && b.xml_codec_module().is_none())
        {
            return Err(fail(
                "",
                "",
                "custom codec bindings require a declared callable signature",
            ));
        }

        let names = crate::generator::model_names(bundle)?;
        let nested = crate::generator::nested_targets(bundle);
        // Separate derived-format mappings (`mappings.jsonl`, `mappings.hash`)
        // use the same key-value codec contract as JSON. Models declaring one
        // get a nested override artifact compiled from the projected mapping
        // so the public `*_jsonl`/`*_hash` entry points honor it.
        let jsonl_override_ids: BTreeSet<String> = if flavor.toml() || flavor.yaml() {
            BTreeSet::new()
        } else {
            bundle
                .models
                .iter()
                .filter(|(_, model)| model.mappings.jsonl.is_some())
                .map(|(id, _)| id.clone())
                .collect()
        };
        let hash_override_ids: BTreeSet<String> = if flavor.toml() || flavor.yaml() {
            BTreeSet::new()
        } else {
            bundle
                .models
                .iter()
                .filter(|(_, model)| model.mappings.hash.is_some())
                .map(|(id, _)| id.clone())
                .collect()
        };
        let mut out = include_str!("runtime.rs.txt").to_owned();
        // A bundle with a `hash` attribute reads numbers loosely at parse time (the
        // hash decides which spellings it can hold) and refuses them everywhere else
        // in a walk of the decoded model (`strict_*`); other bundles keep the strict
        // parse-time refusal.
        let has_hash = bundle.models.values().any(|m| {
            m.attributes.iter().any(|a| {
                matches!(
                    a.value_type,
                    TypeRef::Builtin {
                        name: BuiltinType::Hash
                    }
                )
            })
        });
        writeln!(out, "const NEUTRAL_NUMBERS: bool = {has_hash};").unwrap();
        writeln!(
            out,
            "const RUBY_JSON_FORMAT: bool = {};",
            flavor.ruby_json_format()
        )
        .unwrap();
        writeln!(
            out,
            "const RUBY_JSON_TEXT: bool = {};",
            flavor.ruby_json_format()
        )
        .unwrap();
        // Role prefixes (read_, write_, decode_, hydrate_, unkey_, encode_, key_)
        // never prefix one another, so model names cannot alias across roles;
        // this check proves it for the emitted set instead of assuming it.
        let mut functions = BTreeSet::new();
        let hooked_ids = hooked_models(bundle);
        let hooked = !hooked_ids.is_empty();
        let mut type_names: BTreeSet<String> = names.values().cloned().collect();
        if hooked {
            out.push_str(HOOK_SUPPORT);
            let hooked_names: Vec<String> = hooked_ids.iter().map(|id| names[id].clone()).collect();
            for item in ["JsonHooks", "NoJsonHooks", "JsonCx"] {
                if !type_names.insert(item.to_owned()) {
                    return Err(fail("", "", "emitted hook type name collision"));
                }
            }
            for name in &hooked_names {
                for item in [format!("{name}Hooks"), format!("{name}NoHooks")] {
                    if !type_names.insert(item.clone()) {
                        return Err(fail("", "", "emitted hook name collision"));
                    }
                }
            }
            emit_json_hook_aggregate(&mut out, &hooked_names);
        }
        let sort = crate::generator::has_collection_sort(bundle);
        let sort_read = if sort {
            "model.__lml_sort_collections();"
        } else {
            ""
        };
        let sort_write = if sort {
            "let mut sorted = model.clone(); sorted.__lml_sort_collections(); let model = &sorted;"
        } else {
            ""
        };
        for (id, model) in &bundle.models {
            let name = &names[id];
            for function in [
                format!("read_{name}_json"),
                format!("read_{name}_hash"),
                format!("write_{name}_hash"),
                format!("read_{name}_jsonl"),
                format!("write_{name}_jsonl"),
                format!("write_{name}_json"),
                format!("read_{name}_json_ruby"),
                format!("write_{name}_json_ruby"),
                format!("read_{name}_json_profile"),
                format!("read_{name}_json_profile_with"),
                format!("write_{name}_json_profile"),
                format!("read_{name}_json_with_options"),
                format!("read_{name}_json_ruby_with_options"),
                format!("decode_{name}"),
                format!("hydrate_{name}"),
                format!("unkey_{name}"),
                format!("encode_{name}"),
                format!("key_{name}"),
            ] {
                if !functions.insert(function) {
                    return Err(fail(id, "", "emitted function name collision"));
                }
            }
            if hooked {
                for item in [
                    format!("read_{name}_json_with"),
                    format!("write_{name}_json_with"),
                    format!("read_{name}_json_with_profile"),
                    format!("write_{name}_json_with_profile"),
                    format!("decode_{name}_with"),
                    format!("hydrate_{name}_with"),
                    format!("encode_{name}_with"),
                    format!("decode_{name}_json_with_hooks"),
                    format!("encode_{name}_json_with_hooks"),
                ] {
                    if !functions.insert(item) {
                        return Err(fail(id, "", "emitted hook name collision"));
                    }
                }
            }
            if model
                .mappings
                .json
                .as_ref()
                .is_some_and(|m| m.root.is_some() || m.namespace.is_some())
            {
                return Err(fail(
                    id,
                    "",
                    "JSON root/namespace metadata is not implemented",
                ));
            }
            let rules = aliases(model, id)?;
            for rule in &rules {
                check_rule(rule, id, flavor.toml())?;
            }
            let strip = partition_strip_keys(model, bundle, &rules);

            let keyed = keyed(model, bundle, id)?;
            if let Some(k) = &keyed {
                if let Some(members) = k.members() {
                    for member in members {
                        let ident = crate::generator::member_identifier(&member.attribute.name);
                        for function in [
                            format!("unkey_{name}_{ident}"),
                            format!("key_{name}_{ident}"),
                        ] {
                            if !functions.insert(function) {
                                return Err(fail(id, "", "emitted function name collision"));
                            }
                        }
                    }
                }
            }
            if keyed.as_ref().is_some_and(|k| {
                target(k.attribute).is_some_and(|child| hooked_ids.contains(child))
            }) {
                return Err(fail(
                    id,
                    &keyed.as_ref().unwrap().attribute.name,
                    "hooks on a keyed-collection child model are not supported",
                ));
            }
            let guard = provenance_guard(bundle);
            let methods = hook_methods(&rules);
            if !methods.is_empty() && keyed.is_some() {
                return Err(fail(
                    id,
                    "",
                    "hooks on a keyed-collection mapping are not supported",
                ));
            }
            if let Some((bad, _, key)) = methods
                .iter()
                .find(|(n, _, _)| RUST_KEYWORDS.contains(&n.as_str()))
            {
                return Err(fail(id, key, &format!("hook name {bad} is a Rust keyword")));
            }
            let (ordered, strict) = if has_hash {
                (
                    format!("ordered_maps({})?;", q(id)),
                    format!("strict_{name}(&data,{})?;", q(id)),
                )
            } else {
                (String::new(), String::new())
            };
            // The Ruby key-value fast path defers nonempty choice batches,
            // while missing/empty required collections retain eager ingestion checks.
            let mut eager_choices = String::new();
            for attr in &model.attributes {
                if crate::generator::model_choices::choice_attribute(model, &attr.name)
                    && matches!(attr.collection, Collection::Bounded { min: 1.., .. })
                {
                    let field = crate::generator::member_identifier(&attr.name);
                    writeln!(eager_choices,"if !matches!(&model.{field},Presence::Value(v) if !v.is_empty()) {{return Err(failure(ErrorReason::InvalidDocument,{}, {}, \"/input\",\"required choice collection is empty\"));}}",q(id),q(&attr.name)).unwrap();
                }
            }
            emit_json_profiles(&mut out, name, id);
            if !hooked && methods.is_empty() {
                writeln!(out,"#[allow(non_snake_case)]\nfn read_{name}_json_profile(input:&str,ruby:bool)->ContractResult<{name}>{{ read_{name}_json_profile_with(input,ruby,false,Some(100)) }}").unwrap();
                writeln!(out,"#[allow(non_snake_case)]\nfn read_{name}_json_profile_with(input:&str,ruby:bool,allow_duplicate_key:bool,max_nesting:Option<i64>)->ContractResult<{name}>{{{ordered}let data=decode_{name}(parse_json_options(input,{},ruby,allow_duplicate_key,max_nesting)?,ruby)?;{strict} let mut model:{name}=serde_json::from_value(data).map_err(|e|failure(ErrorReason::InvalidDocument,{}, \"\", \"/input\",e))?; {RUBY_DEFAULTS}{sort_read}{eager_choices}model.validate_shape().map_err(|e|failure(ErrorReason::InvalidDocument,e.model_id,e.attribute,\"/input\",e.reason))?;Ok(model)}}",q(id),q(id)).unwrap();
                writeln!(out,"#[allow(non_snake_case)]\nfn write_{name}_json_profile_value(model:&{name},ruby:bool)->ContractResult<Value>{{{ordered}model.validate_shape().map_err(|e|failure(ErrorReason::InvalidDocument,e.model_id,e.attribute,\"/output\",e.reason))?;{guard}{sort_write}let data=serde_json::to_value(model).map_err(|e|failure(ErrorReason::InvalidDocument,{}, \"\", \"/output\",e))?;encode_{name}(data,ruby)}}",q(id)).unwrap();
                writeln!(out,"#[allow(non_snake_case)]\nfn write_{name}_json_profile(model:&{name},ruby:bool)->ContractResult<String>{{let data=write_{name}_json_profile_value(model,ruby)?; serde_json::to_string(&data).map_err(|e|failure(ErrorReason::InvalidDocument,{}, \"\", \"/output\",e))}}",q(id)).unwrap();
            } else {
                let pre = Prelude {
                    ordered: ordered.clone(),
                    guard: guard.to_string(),
                    eager_choices,
                    sort_read,
                    sort_write,
                };
                if methods.is_empty() {
                    emit_unhooked_bundle_entry_points(&mut out, id, name, &pre);
                } else {
                    emit_hooked_entry_points(&mut out, id, name, &methods, &pre);
                }
            }
            emit_format_wrappers(
                &mut out,
                name,
                id,
                hash_override_ids.contains(id),
                jsonl_override_ids.contains(id),
            );
            if has_hash {
                emit_strict(&mut out, id, name, model, &names)?;
            }
            if let Some(k) = &keyed {
                emit_keyed(
                    &mut out, id, name, k, &names, has_hash, flavor, hooked, bundle, bindings,
                )?;
            }
            emit_decode(
                &mut out,
                id,
                name,
                model,
                &rules,
                &strip,
                keyed.as_ref(),
                nested.contains(id),
                flavor,
                has_hash,
                bundle,
                bindings,
                &names,
                hooked,
                &strict,
                &methods,
            )?;
            emit_encode(
                &mut out,
                id,
                name,
                model,
                &rules,
                keyed.as_ref(),
                flavor,
                bundle,
                bindings,
                &names,
                hooked,
                &methods,
            )?;
        }
        if !flavor.toml() && !flavor.yaml() {
            for (module, format, ids) in [
                ("jsonl_override", "jsonl", &jsonl_override_ids),
                ("hash_override", "hash", &hash_override_ids),
            ] {
                if ids.is_empty() {
                    continue;
                }
                let projected = project_mapping_override(bundle, ids, format);
                let nested =
                    RustJsonEmitter::generate_key_codecs(&projected, bindings, KeyFlavor::Json)?;
                let source = nested.get("json_codecs.rs").expect("key codec source");
                out.push_str(&nest_generated_module(source, module));
            }
        }
        #[cfg(feature = "yaml")]
        if flavor.yaml() {
            return yaml::finish(bundle, &names, out);
        }
        Ok(BTreeMap::from([("json_codecs.rs".into(), out)]))
    }
}

/// Projects one derived-format mapping over every model's JSON mapping, so
/// re-emitting the key codec generates that format's read/write bodies.
/// Derived mappings are cleared to keep the nested emission override-free.
fn project_mapping_override(bundle: &Bundle, ids: &BTreeSet<String>, format: &str) -> Bundle {
    let mut projected = bundle.clone();
    for (id, model) in &mut projected.models {
        let replacement = if ids.contains(id) {
            match format {
                "jsonl" => model.mappings.jsonl.as_deref().cloned(),
                "hash" => model.mappings.hash.as_deref().cloned(),
                "yamls" => model.mappings.yamls.as_deref().cloned(),
                _ => None,
            }
        } else {
            None
        };
        if let Some(replacement) = replacement {
            model.mappings.json = Some(replacement);
        }
        model.mappings.jsonl = None;
        model.mappings.yamls = None;
        model.mappings.hash = None;
    }
    projected
}

/// Wraps a generated codec source in a nested module, rebasing its
/// `super::` imports on the enclosing generated module.
fn nest_generated_module(source: &str, module: &str) -> String {
    let adjusted = source
        .replace("use super::models::*;", "use super::super::models::*;")
        .replace("use super::contracts::{", "use super::super::contracts::{")
        .replace("super::values::", "super::super::values::");
    format!("\n#[allow(dead_code)]\nmod {module} {{\n{adjusted}\n}}\n")
}
/// Ruby TOML type serializers: booleans and symbols ride the wire as
/// strings (`"true"`, `":name:"`) and cast back on read; native TOML
/// datetimes keep the explicit lexical-binding contract.
fn toml_member(out: &mut String, a: &Attribute, _id: &str, encode: bool) {
    let TypeRef::Builtin { name } = &a.value_type else {
        return;
    };
    let transform = match name {
        BuiltinType::Boolean if encode => {
            "if let Value::Bool(flag)=&value { *value=Value::String(flag.to_string()); }"
        }
        BuiltinType::Boolean => {
            "if let Value::String(s)=&value { let lowered=s.to_ascii_lowercase(); \
             if matches!(lowered.as_str(),\"true\"|\"t\"|\"yes\"|\"y\"|\"1\"){*value=Value::Bool(true);} \
             else if matches!(lowered.as_str(),\"false\"|\"f\"|\"no\"|\"n\"|\"0\"){*value=Value::Bool(false);} }"
        }
        BuiltinType::Symbol if encode => {
            "if let Value::String(text)=&value { if !(text.len()>=3 && text.starts_with(':') && text.ends_with(':')) { *value=Value::String(format!(\":{text}:\")); } }"
        }
        BuiltinType::Symbol => {
            "if let Value::String(text)=&value { if text.len()>=3 && text.starts_with(':') && text.ends_with(':') { *value=Value::String(text[1..text.len()-1].to_owned()); } }"
        }
        _ => return,
    };
    if matches!(a.collection, Collection::Bounded { .. }) {
        writeln!(
            out,
            "if let Value::Array(values) = &mut v {{ for value in values {{ {transform} }} }}"
        )
        .unwrap();
    } else {
        writeln!(out, "{{ let value = &mut v; {transform} }}").unwrap();
    }
}
/// The model records `apply_defaults` provenance exactly when a member declares a default.
fn tracks_defaults(model: &ModelDocument) -> bool {
    model
        .attributes
        .iter()
        .any(|a| matches!(a.default, DefaultValue::Present(_)))
}
/// Serializing models for the wire also emits their applied-default lists.
fn provenance_guard(bundle: &Bundle) -> &'static str {
    if bundle.models.values().any(tracks_defaults)
        || !crate::generator::nested_targets(bundle).is_empty()
    {
        "let _provenance=ProvenanceWire::enter();"
    } else {
        ""
    }
}
/// Models whose JSON mapping carries at least one `custom` hook.
fn hooked_models(bundle: &Bundle) -> BTreeSet<String> {
    bundle
        .models
        .iter()
        .filter(|(_, m)| {
            m.mappings
                .json
                .as_ref()
                .is_some_and(|j| j.rules.iter().any(|r| r.custom.is_some()))
        })
        .map(|(id, _)| id.clone())
        .collect()
}
/// Aggregate hook wiring for a bundle with JSON hooks: `JsonHooks<S>` is
/// every hooked model's trait at once, the per-call context threads the
/// explicit hook implementation and application state, and `NoJsonHooks`
/// provides the all-stubs implementation. Nested models receive the same
/// context, so hooks run wherever a hooked model appears (Ruby's method
/// hooks on model classes behave the same way).
fn emit_json_hook_aggregate(out: &mut String, hooked: &[String]) {
    let bound = hooked
        .iter()
        .map(|m| format!("{m}Hooks<S>"))
        .collect::<Vec<_>>()
        .join(" + ");
    writeln!(
        out,
        "/// Handwritten hooks for every hooked model in this bundle. `S` is the explicit application state.\npub trait JsonHooks<S>: {bound} {{}}\nimpl<S, T: {bound}> JsonHooks<S> for T {{}}\n/// No hooks installed: every attempted hook direction fails with `custom_serialization`.\npub struct NoJsonHooks;"
    )
    .unwrap();
    for m in hooked {
        writeln!(out, "impl<S> {m}Hooks<S> for NoJsonHooks {{}}").unwrap();
    }
    out.push_str("/// Trusted handwritten hooks plus the explicit application state, for one read or write call.\npub struct JsonCx<'a, S, H: ?Sized> { pub hooks: &'a H, pub state: &'a mut S }\n");
}
// Defaults are applied to typed models, including nested fields, after decoding
// and before validation. The standard profile still validates the authored data.
const RUBY_DEFAULTS: &str = "if ruby { model.apply_defaults().map_err(|e|failure(ErrorReason::InvalidDocument,e.model_id,e.attribute,\"/input\",e.reason))?; }\n";

fn emit_json_profiles(out: &mut String, name: &str, id: &str) {
    for (suffix, ruby) in [("", false), ("_ruby", true)] {
        if ruby {
            out.push_str("/// Read with Ruby defaults and initialize_empty before validation.\n");
        }
        writeln!(out, "#[allow(non_snake_case)]\npub fn read_{name}_json{suffix}(input:&str)->ContractResult<{name}>{{ read_{name}_json_profile(input,{ruby}) }}").unwrap();
        writeln!(out, "#[allow(non_snake_case)]\npub fn read_{name}_json{suffix}_with_options(input:&str, options:&lutaml_rs::json_options::JsonParserOptions)->ContractResult<{name}>{{ read_{name}_json_profile_with(input,{ruby},options.allow_duplicate_key,options.max_nesting) }}").unwrap();
        if ruby {
            out.push_str("/// Write with the mapping's nil policy for absent fields.\n");
        }
        writeln!(out, "#[allow(non_snake_case)]\npub fn write_{name}_json{suffix}(model:&{name})->ContractResult<String>{{ write_{name}_json_profile(model,{ruby}) }}").unwrap();
        writeln!(out, "#[allow(non_snake_case)]\npub fn write_{name}_json{suffix}_with_options(model:&{name}, options:&lutaml_rs::json_options::JsonGeneratorOptions)->ContractResult<String>{{ let data=write_{name}_json_profile_value(model,{ruby})?; lutaml_rs::json_options::generate_with_options(&data,options).map_err(|e|failure(ErrorReason::InvalidDocument,{}, \"\", \"/output\",e)) }}", q(id)).unwrap();
    }
}
const HOOK_SUPPORT: &str = "// Handwritten serialization hooks: see the `<Model>Hooks` traits.\n";
/// Statements every generated entry point of one model starts with.
struct Prelude {
    ordered: String,
    guard: String,
    eager_choices: String,
    sort_read: &'static str,
    sort_write: &'static str,
}
fn emit_format_wrappers(
    out: &mut String,
    name: &str,
    id: &str,
    hash_override: bool,
    jsonl_override: bool,
) {
    let id = q(id);
    let (hash_read, hash_write) = if hash_override {
        (
            format!("hash_override::read_{name}_json_ruby"),
            format!("hash_override::write_{name}_json_ruby"),
        )
    } else {
        (
            format!("read_{name}_json_ruby"),
            format!("write_{name}_json_ruby"),
        )
    };
    let (jsonl_read, jsonl_write) = if jsonl_override {
        (
            format!("jsonl_override::read_{name}_json_ruby"),
            format!("jsonl_override::write_{name}_json_ruby"),
        )
    } else {
        (
            format!("read_{name}_json_ruby"),
            format!("write_{name}_json_ruby"),
        )
    };
    writeln!(out, r#"
/// Read a structured Hash using the Ruby JSON mapping and value rules.
#[allow(non_snake_case)]
pub fn read_{name}_hash(input: &Map<String, Value>) -> ContractResult<{name}> {{
    {hash_read}(&Value::Object(input.clone()).to_string())
}}

/// Write the mapped model as a structured Hash.
#[allow(non_snake_case)]
pub fn write_{name}_hash(model: &{name}) -> ContractResult<Map<String, Value>> {{
    let wire = {hash_write}(model)?;
    serde_json::from_str(&wire)
        .map_err(|e| failure(ErrorReason::InvalidDocument,{id},"","/output",e))
}}

/// Read a JSON Lines stream. Report malformed JSON lines by their one-based
/// line number. Valid JSON that fails model validation returns a contract error.
#[allow(non_snake_case)]
pub fn read_{name}_jsonl(input: &str, warn: impl std::ops::FnMut(usize, &serde_json::Error)) -> ContractResult<Vec<{name}>> {{
    read_json_lines(input, {jsonl_read}, warn)
}}

/// Write compact JSON records separated by newlines.
#[allow(non_snake_case)]
pub fn write_{name}_jsonl(models: &[{name}]) -> ContractResult<String> {{
    models.iter().map({jsonl_write}).collect::<ContractResult<Vec<_>>>().map(|lines| lines.join("\n"))
}}
"#).unwrap();
}

/// Entry points for a model with no hooks of its own inside a hooked bundle:
/// hooks still thread through because a nested member may be hooked.
fn emit_unhooked_bundle_entry_points(out: &mut String, id: &str, name: &str, pre: &Prelude) {
    let (qid, ordered, guard) = (q(id), &pre.ordered, &pre.guard);
    let (sort_read, sort_write, eager) = (pre.sort_read, pre.sort_write, &pre.eager_choices);
    writeln!(out, "#[allow(non_snake_case)]\npub fn read_{name}_json_with<S,H:JsonHooks<S>>(input:&str,hooks:&H,state:&mut S)->ContractResult<{name}>{{ let mut cx=JsonCx{{hooks,state}}; read_{name}_json_with_profile(input,&mut cx,false,false,Some(100)) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\npub fn write_{name}_json_with<S,H:JsonHooks<S>>(model:&{name},hooks:&H,state:&mut S)->ContractResult<String>{{ let mut cx=JsonCx{{hooks,state}}; write_{name}_json_with_profile(model,&mut cx,false) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn read_{name}_json_profile(input:&str,ruby:bool)->ContractResult<{name}>{{ let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; read_{name}_json_with_profile(input,&mut cx,ruby,false,Some(100)) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn read_{name}_json_profile_with(input:&str,ruby:bool,allow_duplicate_key:bool,max_nesting:Option<i64>)->ContractResult<{name}>{{ let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; read_{name}_json_with_profile(input,&mut cx,ruby,allow_duplicate_key,max_nesting) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn write_{name}_json_profile(model:&{name},ruby:bool)->ContractResult<String>{{ let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; write_{name}_json_with_profile(model,&mut cx,ruby) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn read_{name}_json_with_profile<S,H:JsonHooks<S>>(input:&str,cx:&mut JsonCx<'_,S,H>,ruby:bool,allow_duplicate_key:bool,max_nesting:Option<i64>)->ContractResult<{name}>{{{ordered}let data=decode_{name}_json_with_hooks(parse_json_options(input,{qid},ruby,allow_duplicate_key,max_nesting)?,cx,ruby)?; let mut model:{name}=serde_json::from_value(data).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/input\",e))?; {RUBY_DEFAULTS}{sort_read}{eager}model.validate_shape().map_err(|e|failure(ErrorReason::InvalidDocument,e.model_id,e.attribute,\"/input\",e.reason))?;Ok(model)}}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn write_{name}_json_with_profile_value<S,H:JsonHooks<S>>(model:&{name},cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<Value>{{{ordered}model.validate_shape().map_err(|e|failure(ErrorReason::InvalidDocument,e.model_id,e.attribute,\"/output\",e.reason))?;{guard}{sort_write}let data=serde_json::to_value(model).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/output\",e))?;encode_{name}_json_with_hooks(data,cx,ruby)}}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn write_{name}_json_with_profile<S,H:JsonHooks<S>>(model:&{name},cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<String>{{let data=write_{name}_json_with_profile_value(model,cx,ruby)?; serde_json::to_string(&data).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/output\",e))}}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn write_{name}_json_profile_value(model:&{name},ruby:bool)->ContractResult<Value>{{ let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; write_{name}_json_with_profile_value(model,&mut cx,ruby) }}").unwrap();
}

/// The hook trait with failing stubs, the no-hook stub type, and the `_with` entry points.
fn emit_hooked_entry_points(
    out: &mut String,
    id: &str,
    name: &str,
    methods: &[(String, bool, String)],
    pre: &Prelude,
) {
    let (qid, ordered, guard) = (q(id), &pre.ordered, &pre.guard);
    let (sort_read, sort_write, eager) = (pre.sort_read, pre.sort_write, &pre.eager_choices);
    writeln!(out, "/// Trusted handwritten hooks for {id}. `S` is the explicit application state for values that live only in hooks.\n/// Every method defaults to a stub failing with `custom_serialization`; override only what the document declares.\n#[allow(non_camel_case_types)]\npub trait {name}Hooks<S> {{").unwrap();
    for (hook, read, key) in methods {
        if *read {
            writeln!(out,"/// READ hook (model, wire member value, state): runs only when a read reaches its key, after the declared\n/// data is built and BEFORE validation, so it may fill a declared (even required) member.\nfn {hook}(&self, _model:&mut {name}, _value:&Value, _state:&mut S)->ContractResult<()> {{ Err(failure(ErrorReason::CustomSerialization,{},\"\",{},{})) }}",q(id),q(&format!("/{key}")),q(&format!("the handwritten read hook {hook} is not implemented"))).unwrap();
        } else {
            writeln!(out,"/// WRITE hook (model, document object, state): runs on every write of the model; fills the document object.\nfn {hook}(&self, _model:&{name}, _document:&mut Map<String,Value>, _state:&mut S)->ContractResult<()> {{ Err(failure(ErrorReason::CustomSerialization,{},\"\",{},{})) }}",q(id),q(&format!("/{key}")),q(&format!("the handwritten write hook {hook} is not implemented"))).unwrap();
        }
    }
    writeln!(out,"}}\n/// No hooks installed: every attempted hook direction fails with `custom_serialization`.\n#[allow(non_camel_case_types)]\npub struct {name}NoHooks;\nimpl<S> {name}Hooks<S> for {name}NoHooks {{}}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn read_{name}_json_profile(input:&str,ruby:bool)->ContractResult<{name}>{{ let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; read_{name}_json_with_profile(input,&mut cx,ruby,false,Some(100)) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn read_{name}_json_profile_with(input:&str,ruby:bool,allow_duplicate_key:bool,max_nesting:Option<i64>)->ContractResult<{name}>{{ let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; read_{name}_json_with_profile(input,&mut cx,ruby,allow_duplicate_key,max_nesting) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn write_{name}_json_profile(model:&{name},ruby:bool)->ContractResult<String>{{ let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; write_{name}_json_with_profile(model,&mut cx,ruby) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\npub fn read_{name}_json_with<S,H:JsonHooks<S>>(input:&str,hooks:&H,state:&mut S)->ContractResult<{name}>{{ let mut cx=JsonCx{{hooks,state}}; read_{name}_json_with_profile(input,&mut cx,false,false,Some(100)) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\npub fn write_{name}_json_with<S,H:JsonHooks<S>>(model:&{name},hooks:&H,state:&mut S)->ContractResult<String>{{ let mut cx=JsonCx{{hooks,state}}; write_{name}_json_with_profile(model,&mut cx,false) }}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn read_{name}_json_with_profile<S,H:JsonHooks<S>>(input:&str,cx:&mut JsonCx<'_,S,H>,ruby:bool,allow_duplicate_key:bool,max_nesting:Option<i64>)->ContractResult<{name}>{{{ordered}let data=decode_{name}_json_with_hooks(parse_json_options(input,{qid},ruby,allow_duplicate_key,max_nesting)?,cx,ruby)?; let mut model:{name}=serde_json::from_value(data).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/input\",e))?; {RUBY_DEFAULTS}{sort_read}{eager}model.validate_shape().map_err(|e|failure(ErrorReason::InvalidDocument,e.model_id,e.attribute,\"/input\",e.reason))?;Ok(model)}}").unwrap();
    // WRITE: declared data encodes first; every write reaches each hook-owned rule in rule order.
    writeln!(out, "#[allow(non_snake_case)]\nfn write_{name}_json_with_profile_value<S,H:JsonHooks<S>>(model:&{name},cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<Value>{{{ordered}model.validate_shape().map_err(|e|failure(ErrorReason::InvalidDocument,e.model_id,e.attribute,\"/output\",e.reason))?;{guard}{sort_write}let data=serde_json::to_value(model).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/output\",e))?;encode_{name}_json_with_hooks(data,cx,ruby)}}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn write_{name}_json_with_profile<S,H:JsonHooks<S>>(model:&{name},cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<String>{{let data=write_{name}_json_with_profile_value(model,cx,ruby)?; serde_json::to_string(&data).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/output\",e))}}").unwrap();
    writeln!(out, "#[allow(non_snake_case)]\nfn write_{name}_json_profile_value(model:&{name},ruby:bool)->ContractResult<Value>{{ let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; write_{name}_json_with_profile_value(model,&mut cx,ruby) }}").unwrap();
}

#[allow(clippy::too_many_arguments)]
fn emit_decode(
    out: &mut String,
    id: &str,
    name: &str,
    model: &ModelDocument,
    rules: &[KeyRule],
    strip: &BTreeMap<String, Vec<String>>,
    keyed: Option<&Keyed<'_>>,
    nested: bool,
    flavor: KeyFlavor,
    has_hash: bool,
    bundle: &Bundle,
    bindings: &TypeBindings,
    names: &BTreeMap<String, String>,
    hooked: bool,
    strict: &str,
    methods: &[(String, bool, String)],
) -> ContractResult<()> {
    if hooked {
        emit_hydrate_body(
            out, id, name, model, keyed, flavor, bundle, bindings, names, true,
        )?;
        writeln!(out, "#[allow(non_snake_case, unused_variables)]\nfn decode_{name}_with<S,H:JsonHooks<S>>(input:Value,cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<Value>{{").unwrap();
        emit_decode_body(
            out, id, name, model, rules, strip, keyed, nested, flavor, has_hash, true,
        );
        writeln!(out, "#[allow(non_snake_case)]\nfn decode_{name}(input:Value,ruby:bool)->ContractResult<Value>{{let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; decode_{name}_with(input,&mut cx,ruby)}}").unwrap();
        emit_decode_json_with_hooks(out, id, name, rules, strict, methods);
    } else {
        writeln!(out, "#[allow(non_snake_case)]\nfn decode_{name}(input:Value,ruby:bool)->ContractResult<Value>{{").unwrap();
        emit_decode_body(
            out, id, name, model, rules, strip, keyed, nested, flavor, has_hash, false,
        );
        emit_hydrate_body(
            out, id, name, model, keyed, flavor, bundle, bindings, names, false,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_decode_body(
    out: &mut String,
    id: &str,
    name: &str,
    model: &ModelDocument,
    rules: &[KeyRule],
    strip: &BTreeMap<String, Vec<String>>,
    keyed: Option<&Keyed<'_>>,
    nested: bool,
    flavor: KeyFlavor,
    has_hash: bool,
    hooked: bool,
) {
    let qid = q(id);
    let cx_args = if hooked { ",cx" } else { "" };
    let hydrate_call = if hooked {
        format!("hydrate_{name}_with(data,cx,ruby)")
    } else {
        format!("hydrate_{name}(data,ruby)")
    };
    out.push_str(&format!(
        "let mut wire=object(input,{qid})?; let mut data=Map::new();\n"
    ));
    if nested {
        out.push_str(
            "if wire.is_empty(){data.insert(\"__lml_empty\".into(),Value::Bool(true));}\n",
        );
    }
    if keyed.is_some_and(|k| k.root) {
        let k = keyed.unwrap();
        if let Some(members) = k.members() {
            let mut discriminators: Vec<String> = Vec::new();
            let mut tested: Vec<String> = Vec::new();
            let mut plain = false;
            let mut raise = false;
            for member in members {
                if member.rule.when_attribute().is_empty() {
                    plain = true;
                } else {
                    discriminators.push(when_pairs_literal(member.rule));
                    for name in member.rule.when_attribute().keys() {
                        if !tested.contains(name) {
                            tested.push(name.clone());
                        }
                    }
                }
                if member.rule.unmatched.is_raise() {
                    raise = true;
                }
            }
            out.push_str("let __wire=Value::Object(std::mem::take(&mut wire));\n");
            if raise && !plain {
                writeln!(
                    out,
                    "when_check_unclaimed_keyed({qid}, {},&__wire, &[{}], &[{}])?;",
                    q(members
                        .first()
                        .map(|m| m
                            .rule
                            .key
                            .first()
                            .cloned()
                            .unwrap_or_else(|| m.rule.to.clone()))
                        .unwrap_or_default()
                        .as_str()),
                    discriminators.join(", "),
                    tested.iter().map(|n| q(n)).collect::<Vec<_>>().join(", ")
                )
                .unwrap();
            }
            for member in members {
                let ident = crate::generator::member_identifier(&member.attribute.name);
                writeln!(
                    out,
                    "{{ let filtered=when_keyed_filter(__wire.clone(), {}, &[{}]); data.insert({}.into(), unkey_{name}_{ident}(filtered{cx_args},ruby)?); }}",
                    when_pairs_literal(member.rule),
                    discriminators.join(", "),
                    q(&member.attribute.name)
                )
                .unwrap();
            }
        } else {
            writeln!(out,"data.insert({}.into(), unkey_{name}(Value::Object(std::mem::take(&mut wire)){cx_args},ruby)?);",q(&k.attribute.name)).unwrap();
        }
    } else {
        let groups = partition_groups(rules);
        let mut handled: BTreeSet<String> = BTreeSet::new();
        for (index, rule) in rules.iter().enumerate() {
            if read_by_hook(rule) {
                continue;
            }
            let wire_key = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
            if let Some(members) = groups.get(&wire_key) {
                if members.contains(&index) {
                    if handled.insert(wire_key.clone()) {
                        emit_partition_decode(out, model, rules, strip, &wire_key, members, &qid);
                    }
                    continue;
                }
            }
            out.push_str("{ let mut selected=None;\n");
            for key in &rule.key {
                writeln!(out,"if let Some(v)=wire.remove({}) {{ if selected.is_some() {{ return Err(failure(ErrorReason::InvalidDocument,{qid}, {}, \"/input\", \"multiple aliases for member\")); }} selected=Some(v); }}",q(key),q(&rule.to)).unwrap();
            }
            writeln!(
                out,
                "if let Some(v)=selected {{ data.insert({}.into(),v); }} }}",
                q(&rule.to)
            )
            .unwrap();
        }
    }
    if model.ordered_content.is_some() {
        out.push_str("if let Some(v)=wire.remove(\"__lml_content\"){");
        if flavor.toml() {
            writeln!(
                out,
                "lutaml_rs::toml_rt::reject_datetime(&v,{},\"__lml_content\",\"untyped\",true)?;",
                q(id)
            )
            .unwrap();
        }
        out.push_str("data.insert(\"__lml_content\".into(),v); }\n");
    }
    let loose = if has_hash {
        format!("for v in wire.values(){{no_loose(v,{qid})?;}}")
    } else {
        String::new()
    };
    let reject_unknown = if flavor.toml() {
        format!("for (key,v) in &wire {{lutaml_rs::toml_rt::reject_datetime(v,{qid},key,\"untyped\",true)?;}}")
    } else {
        String::new()
    };
    writeln!(out,"if !wire.is_empty(){{{reject_unknown}{loose}return Err(failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/input\", \"unknown wire key\"));}} {hydrate_call} }}").unwrap();
}

/// Generated decode of one `when_attribute` partition group: the shared wire
/// key is read once and each rule receives its filtered occurrence value.
fn emit_partition_decode(
    out: &mut String,
    model: &ModelDocument,
    rules: &[KeyRule],
    strip: &BTreeMap<String, Vec<String>>,
    wire_key: &str,
    members: &[usize],
    qid: &str,
) {
    let mut keys: Vec<&str> = Vec::new();
    for &index in members {
        for key in &rules[index].key {
            if !keys.contains(&key.as_str()) {
                keys.push(key.as_str());
            }
        }
    }
    out.push_str("{ let mut selected=None;\n");
    for key in &keys {
        writeln!(out,"if let Some(v)=wire.remove({}) {{ if selected.is_some() {{ return Err(failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/input\", \"multiple aliases for member\")); }} selected=Some(v); }}",q(key)).unwrap();
    }
    out.push_str("if let Some(v)=selected {\n");
    let has_plain = members
        .iter()
        .any(|&index| rules[index].when_attribute().is_empty());
    let raise = members
        .iter()
        .any(|&index| rules[index].unmatched.is_raise());
    let discriminators: Vec<String> = members
        .iter()
        .filter(|&&index| !rules[index].when_attribute().is_empty())
        .map(|&index| when_pairs_literal(&rules[index]))
        .collect();
    let keyed = members.iter().all(|&index| {
        rules[index]
            .child_mappings
            .as_ref()
            .is_some_and(|d| !d.is_empty())
            || rules[index]
                .root_mappings
                .as_ref()
                .is_some_and(|d| !d.is_empty())
    });
    if raise && !has_plain {
        let mut tested: Vec<String> = Vec::new();
        for &index in members {
            for name in rules[index].when_attribute().keys() {
                if !tested.iter().any(|existing| existing == name) {
                    tested.push(name.clone());
                }
            }
        }
        let checker = if keyed { "_keyed" } else { "" };
        writeln!(
            out,
            "when_check_unclaimed{checker}({qid}, {}, &v, &[{}], &[{}])?;",
            q(wire_key),
            discriminators.join(", "),
            tested
                .iter()
                .map(|name| q(name))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }
    for &index in members {
        let rule = &rules[index];
        if read_by_hook(rule) {
            continue;
        }
        let expr = if keyed {
            format!(
                "when_keyed_filter(v.clone(), {}, &[{}])",
                when_pairs_literal(rule),
                discriminators.join(", ")
            )
        } else {
            let collection = model
                .attributes
                .iter()
                .find(|attribute| attribute.name == rule.to)
                .is_some_and(|attribute| {
                    matches!(attribute.collection, Collection::Bounded { .. })
                });
            let filtered = format!(
                "when_filter(v.clone(), {}, &[{}], {collection})",
                when_pairs_literal(rule),
                discriminators.join(", ")
            );
            match strip.get(&rule.to) {
                Some(keys) if !keys.is_empty() => format!(
                    "when_strip({filtered}, &[{}])",
                    keys.iter().map(|key| q(key)).collect::<Vec<_>>().join(", ")
                ),
                _ => filtered,
            }
        };
        writeln!(out, "data.insert({}.into(), {expr});", q(&rule.to)).unwrap();
    }
    out.push_str("} }\n");
}

#[allow(clippy::too_many_arguments)]
fn emit_hydrate_body(
    out: &mut String,
    id: &str,
    name: &str,
    model: &ModelDocument,
    keyed: Option<&Keyed<'_>>,
    flavor: KeyFlavor,
    bundle: &Bundle,
    bindings: &TypeBindings,
    names: &BTreeMap<String, String>,
    hooked: bool,
) -> ContractResult<()> {
    if hooked {
        writeln!(out, "#[allow(non_snake_case, unused_variables)]\nfn hydrate_{name}_with<S,H:JsonHooks<S>>(mut data:Map<String,Value>,cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<Value>{{let _ = ruby;").unwrap();
    } else {
        writeln!(out, "#[allow(non_snake_case)]\nfn hydrate_{name}(mut data:Map<String,Value>,ruby:bool)->ContractResult<Value>{{let _ = ruby;").unwrap();
    }
    let cx_args = if hooked { ",cx" } else { "" };
    for a in &model.attributes {
        let keyed_covers = keyed.is_some_and(|k| k.covers(&a.name));
        let keyed_root_attr = keyed.is_some_and(|k| k.root) && keyed_covers;
        let keyed_attr = keyed.is_some_and(|k| !k.root) && keyed_covers;
        writeln!(out, "if let Some(mut v)=data.remove({}){{", q(&a.name)).unwrap();
        if flavor.toml() && !keyed_root_attr {
            emit_toml_datetime(out, a, id, bindings);
        }
        if keyed_attr {
            let unkey = if keyed.and_then(|k| k.members()).is_some() {
                format!(
                    "unkey_{name}_{}",
                    crate::generator::member_identifier(&a.name)
                )
            } else {
                format!("unkey_{name}")
            };
            writeln!(out, "if !v.is_null(){{v={unkey}(v{cx_args},ruby)?;}}").unwrap();
        } else if !keyed_root_attr {
            #[cfg(feature = "yaml")]
            if flavor.yaml() {
                yaml::numeric_member(out, a, id, false);
                yaml::coerce_member(out, a, id);
            }
            if flavor.toml() {
                toml_member(out, a, id, false);
            }
            member(out, a, id, names, false, hooked, bundle, bindings, flavor)?;
        }
        writeln!(out, "data.insert({}.into(),v);}}", q(&a.name)).unwrap();
    }
    out.push_str("Ok(Value::Object(data))}\n");
    Ok(())
}

fn emit_decode_json_with_hooks(
    out: &mut String,
    id: &str,
    name: &str,
    rules: &[KeyRule],
    strict: &str,
    methods: &[(String, bool, String)],
) {
    let qid = q(id);
    writeln!(out, "#[allow(non_snake_case)]\nfn decode_{name}_json_with_hooks<S,H:JsonHooks<S>>(input:Value,cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<Value>{{").unwrap();
    if methods.is_empty() {
        writeln!(
            out,
            "let data=decode_{name}_with(input,cx,ruby)?; {strict} Ok(data) }}"
        )
        .unwrap();
        return;
    }
    writeln!(
        out,
        "let mut wire=object(input,{qid})?; let mut pending:Vec<(usize,Value)>=Vec::new();"
    )
    .unwrap();
    for (index, rule) in rules.iter().enumerate().filter(|(_, r)| read_by_hook(r)) {
        out.push_str("{ let mut selected=None;\n");
        for key in &rule.key {
            writeln!(out,"if let Some(v)=wire.remove({}) {{ if selected.is_some() {{ return Err(failure(ErrorReason::InvalidDocument,{qid},\"\",\"/input\",\"multiple aliases for member\")); }} selected=Some(({},v)); }}",q(key),q(key)).unwrap();
        }
        match rule.custom.as_ref().and_then(|c| c.from.as_ref()) {
            Some(_) => writeln!(out,"if let Some((_,v))=selected {{ pending.push(({index},v)); }} }}").unwrap(),
            None => writeln!(out,"if let Some((key,_))=selected {{ return Err(failure(ErrorReason::CustomSerialization,{qid},\"\",&format!(\"/{{key}}\"),\"no read hook is declared for this key\")); }} }}").unwrap(),
        }
    }
    writeln!(out,"let data=decode_{name}_with(Value::Object(wire),cx,ruby)?; {strict} let mut model:{name}=serde_json::from_value(data).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/input\",e))?;\nfor (index,v) in pending {{ match index {{").unwrap();
    for (index, rule) in rules.iter().enumerate().filter(|(_, r)| read_by_hook(r)) {
        if let Some(hook) = rule.custom.as_ref().and_then(|c| c.from.as_ref()) {
            writeln!(out, "{index} => {{ let hooks=cx.hooks; let state=&mut *cx.state; <H as {name}Hooks<S>>::{hook}(hooks,&mut model,&v,state)?; }},").unwrap();
        }
    }
    writeln!(out,"_ => unreachable!(\"pending index comes from this function\") }} }}\nserde_json::to_value(&model).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/output\",e)) }}").unwrap();
}

#[allow(clippy::too_many_arguments)]
fn emit_encode(
    out: &mut String,
    id: &str,
    name: &str,
    model: &ModelDocument,
    rules: &[KeyRule],
    keyed: Option<&Keyed<'_>>,
    flavor: KeyFlavor,
    bundle: &Bundle,
    bindings: &TypeBindings,
    names: &BTreeMap<String, String>,
    hooked: bool,
    methods: &[(String, bool, String)],
) -> ContractResult<()> {
    if hooked {
        writeln!(out, "#[allow(non_snake_case, unused_variables)]\nfn encode_{name}_with<S,H:JsonHooks<S>>(input:Value,cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<Value>{{").unwrap();
        emit_encode_body(
            out, id, name, model, rules, keyed, flavor, bundle, bindings, names, true,
        )?;
        writeln!(out, "#[allow(non_snake_case)]\nfn encode_{name}(input:Value,ruby:bool)->ContractResult<Value>{{let mut cx=JsonCx{{hooks:&NoJsonHooks,state:&mut ()}}; encode_{name}_with(input,&mut cx,ruby)}}").unwrap();
        emit_encode_json_with_hooks(out, id, name, rules, methods);
    } else {
        writeln!(out, "#[allow(non_snake_case)]\nfn encode_{name}(input:Value,ruby:bool)->ContractResult<Value>{{").unwrap();
        emit_encode_body(
            out, id, name, model, rules, keyed, flavor, bundle, bindings, names, false,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_encode_body(
    out: &mut String,
    id: &str,
    name: &str,
    model: &ModelDocument,
    rules: &[KeyRule],
    keyed: Option<&Keyed<'_>>,
    flavor: KeyFlavor,
    bundle: &Bundle,
    bindings: &TypeBindings,
    names: &BTreeMap<String, String>,
    hooked: bool,
) -> ContractResult<()> {
    let qid = q(id);
    let cx_args = if hooked { ",cx" } else { "" };
    writeln!(
        out,
        "let _ = ruby;let mut data=object(input,{qid})?;let mut wire=Map::new();"
    )
    .unwrap();
    let root_keyed = keyed.is_some_and(|k| k.root);
    let reads = !root_keyed
        && rules.iter().filter(|r| !write_by_hook(r)).any(|r| {
            model
                .attributes
                .iter()
                .find(|a| a.name == r.to)
                .is_some_and(|a| reads_applied(r, a))
        });
    if tracks_defaults(model) && !reads {
        // The provenance list is consumed here (it is never wire output) but nothing reads it.
        out.push_str("data.remove(\"__lml_applied\");\n");
    } else if tracks_defaults(model) {
        out.push_str("let applied:Vec<String>=match data.remove(\"__lml_applied\"){Some(Value::Array(a))=>a.into_iter().filter_map(|v|v.as_str().map(str::to_owned)).collect(),_=>Vec::new()};\n");
    }
    if root_keyed {
        let k = keyed.unwrap();
        if let Some(members) = k.members() {
            out.push_str("let mut result=Map::new();\n");
            for member in members {
                let ident = crate::generator::member_identifier(&member.attribute.name);
                writeln!(
                    out,
                    "for mut v in data.remove({}).into_iter(){{",
                    q(&member.attribute.name)
                )
                .unwrap();
                policy(out, member.rule, member.attribute);
                writeln!(
                    out,
                    "if !v.is_null(){{let mapped=key_{name}_{ident}(v{cx_args},ruby)?; when_keyed_merge(&mut result, mapped, {});}}}}",
                    when_pairs_literal(member.rule)
                )
                .unwrap();
            }
            out.push_str("Ok(Value::Object(result))}\n");
        } else {
            writeln!(out,"if let Some(v)=data.remove({}){{return key_{name}(v{cx_args},ruby);}}Ok(Value::Object(wire))}}",q(&k.attribute.name)).unwrap();
        }
    } else {
        let groups = partition_groups(rules);
        let mut handled: BTreeSet<String> = BTreeSet::new();
        for (index, rule) in rules.iter().enumerate().filter(|(_, r)| !write_by_hook(r)) {
            let wire_key = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
            if let Some(members) = groups.get(&wire_key) {
                if members.contains(&index) {
                    if handled.insert(wire_key.clone()) {
                        let all_keyed = members.iter().all(|&i| {
                            rules[i]
                                .child_mappings
                                .as_ref()
                                .is_some_and(|d| !d.is_empty())
                                || rules[i]
                                    .root_mappings
                                    .as_ref()
                                    .is_some_and(|d| !d.is_empty())
                        });
                        if all_keyed {
                            emit_keyed_partition_encode(
                                out, name, model, rules, &wire_key, members, cx_args,
                            )?;
                        } else {
                            emit_partition_encode(
                                out, id, model, rules, &wire_key, members, flavor, bundle,
                                bindings, names, hooked,
                            )?;
                        }
                    }
                    continue;
                }
            }
            let a = model.attributes.iter().find(|a| a.name == rule.to).unwrap();
            let absent_as_nil = rule.render.as_ref().is_some_and(|p| {
                !matches!(resolved(&p.nil, RenderAction::Nil), RenderAction::Omit)
            });
            let fallback = if absent_as_nil {
                ".or_else(|| ruby.then_some(Value::Null))"
            } else {
                ""
            };
            writeln!(
                out,
                "for mut v in data.remove({}){fallback}.into_iter(){{",
                q(&rule.to)
            )
            .unwrap();
            policy(out, rule, a);
            if keyed.is_some_and(|k| k.attribute.name == a.name) {
                writeln!(out, "if !v.is_null(){{v=key_{name}(v{cx_args},ruby)?;}}").unwrap();
            } else {
                member(out, a, id, names, true, hooked, bundle, bindings, flavor)?;
                #[cfg(feature = "yaml")]
                if flavor.yaml() {
                    yaml::numeric_member(out, a, id, true);
                }
                if flavor.toml() {
                    toml_member(out, a, id, true);
                }
            }
            writeln!(out, "wire.insert({}.into(),v);}}", q(&rule.key[0])).unwrap();
        }
        if model.ordered_content.is_some() {
            out.push_str("if let Some(v)=data.remove(\"__lml_content\"){wire.insert(\"__lml_content\".into(),v); }\n");
        }
        out.push_str("Ok(Value::Object(wire))}\n");
    }
    Ok(())
}

/// Generated encode of one keyed (`child_mappings`/`root_mappings`)
/// `when_attribute` partition group: each rule's keyed map is merged under the
/// shared wire key in declaration order, each entry value stamped with its
/// rule's discriminator pairs unless it already carries them.
fn emit_keyed_partition_encode(
    out: &mut String,
    name: &str,
    model: &ModelDocument,
    rules: &[KeyRule],
    wire_key: &str,
    members: &[usize],
    cx_args: &str,
) -> ContractResult<()> {
    out.push_str("let mut __keyed=Map::new(); let mut __keyed_present=false;\n");
    for &index in members {
        let rule = &rules[index];
        let a = model
            .attributes
            .iter()
            .find(|a| a.name == rule.to)
            .ok_or_else(|| fail("", &rule.to, "keyed partition names unknown attribute"))?;
        let ident = crate::generator::member_identifier(&a.name);
        writeln!(
            out,
            "for mut v in data.remove({}).into_iter(){{",
            q(&a.name)
        )
        .unwrap();
        policy(out, rule, a);
        writeln!(
            out,
            "if !v.is_null(){{__keyed_present=true; let mapped=key_{name}_{ident}(v{cx_args},ruby)?; when_keyed_merge(&mut __keyed, mapped, {});}}}}",
            when_pairs_literal(rule)
        )
        .unwrap();
    }
    writeln!(
        out,
        "if __keyed_present {{ wire.insert({}.into(), Value::Object(__keyed)); }}",
        q(wire_key)
    )
    .unwrap();
    Ok(())
}

/// Generated encode of one `when_attribute` partition group: every rule's
/// items merge under the shared wire key in declaration order, each stamped
/// with its rule's discriminator pairs unless the item already carries them.
#[allow(clippy::too_many_arguments)]
fn emit_partition_encode(
    out: &mut String,
    id: &str,
    model: &ModelDocument,
    rules: &[KeyRule],
    wire_key: &str,
    members: &[usize],
    flavor: KeyFlavor,
    bundle: &Bundle,
    bindings: &TypeBindings,
    names: &BTreeMap<String, String>,
    hooked: bool,
) -> ContractResult<()> {
    out.push_str("{ let mut items: Vec<Value> = Vec::new(); let mut present = false;\n");
    for &index in members {
        let rule = &rules[index];
        let a = model
            .attributes
            .iter()
            .find(|attribute| attribute.name == rule.to)
            .ok_or_else(|| fail(id, &rule.to, "partition rule targets an unknown attribute"))?;
        let absent_as_nil = rule
            .render
            .as_ref()
            .is_some_and(|p| !matches!(resolved(&p.nil, RenderAction::Nil), RenderAction::Omit));
        let fallback = if absent_as_nil {
            ".or_else(|| ruby.then_some(Value::Null))"
        } else {
            ""
        };
        writeln!(
            out,
            "for mut v in data.remove({}){fallback}.into_iter(){{",
            q(&rule.to)
        )
        .unwrap();
        policy(out, rule, a);
        member(out, a, id, names, true, hooked, bundle, bindings, flavor)?;
        #[cfg(feature = "yaml")]
        if flavor.yaml() {
            yaml::numeric_member(out, a, id, true);
        }
        if flavor.toml() {
            toml_member(out, a, id, true);
        }
        writeln!(
            out,
            "if !v.is_null() {{ present = true; when_merge(&mut items, v, {}); }}",
            when_pairs_literal(rule)
        )
        .unwrap();
        out.push_str("}\n");
    }
    writeln!(
        out,
        "if present {{ wire.insert({}.into(), Value::Array(items)); }} }}",
        q(wire_key)
    )
    .unwrap();
    Ok(())
}

fn emit_encode_json_with_hooks(
    out: &mut String,
    id: &str,
    name: &str,
    rules: &[KeyRule],
    methods: &[(String, bool, String)],
) {
    let qid = q(id);
    writeln!(out, "#[allow(non_snake_case)]\nfn encode_{name}_json_with_hooks<S,H:JsonHooks<S>>(input:Value,cx:&mut JsonCx<'_,S,H>,ruby:bool)->ContractResult<Value>{{").unwrap();
    if methods.is_empty() {
        writeln!(out, "encode_{name}_with(input,cx,ruby) }}").unwrap();
        return;
    }
    writeln!(out,"let wire=encode_{name}_with(input.clone(),cx,ruby)?; let model:{name}=serde_json::from_value(input).map_err(|e|failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/output\",e))?; let Value::Object(mut wire)=wire else {{ return Err(failure(ErrorReason::InvalidDocument,{qid}, \"\", \"/output\", \"expected object\")); }};").unwrap();
    for rule in rules.iter().filter(|r| write_by_hook(r)) {
        let key = rule.key.first().cloned().unwrap_or_default();
        match rule.custom.as_ref().and_then(|c| c.to.as_ref()) {
            Some(hook) => writeln!(out, "{{ let hooks=cx.hooks; let state=&mut *cx.state; <H as {name}Hooks<S>>::{hook}(hooks,&model,&mut wire,state)?; }}").unwrap(),
            None => writeln!(out,"return Err(failure(ErrorReason::CustomSerialization,{qid},\"\",{},\"no write hook is declared for this key\"));",q(&format!("/{key}"))).unwrap(),
        }
    }
    let order = rules
        .iter()
        .filter_map(|r| r.key.first())
        .map(|k| q(k))
        .collect::<Vec<_>>()
        .join(",");
    writeln!(out,"let mut ordered=Map::new(); for key in [{order}] {{ if let Some(v)=wire.remove(key) {{ ordered.insert(key.into(),v); }} }} ordered.extend(wire);\nOk(Value::Object(ordered)) }}").unwrap();
}
fn path_expr(path: &[String]) -> String {
    format!(
        "&[{}]",
        path.iter().map(|s| q(s)).collect::<Vec<_>>().join(",")
    )
}
/// Walks a decoded model refusing every number that is not a plain 64-bit integer,
/// except inside a `hash` attribute, which holds any exact neutral value itself.
fn emit_strict(
    out: &mut String,
    id: &str,
    name: &str,
    model: &ModelDocument,
    names: &BTreeMap<String, String>,
) -> ContractResult<()> {
    writeln!(out,"#[allow(non_snake_case)]\nfn strict_{name}(v:&Value,id:&str)->ContractResult<()>{{let Some(o)=v.as_object() else {{return no_loose(v,id);}}; for (k,x) in o {{ match k.as_str() {{").unwrap();
    for a in &model.attributes {
        if let Some(d) = &a.discriminator {
            let base = target(a)
                .and_then(|t| names.get(t))
                .ok_or_else(|| fail(id, &a.name, "unknown discriminator base"))?;
            let mut arms = String::new();
            for (tag, case) in &d.cases {
                let case = names
                    .get(case)
                    .ok_or_else(|| fail(id, &a.name, "unknown discriminator target"))?;
                write!(arms, "Some({})=>strict_{case}(p,id),", q(tag)).unwrap();
            }
            writeln!(out,"{} => strict_each(x,&|p|match p.get({}).and_then(Value::as_str){{{arms}_=>strict_{base}(p,id)}})?,",q(&a.name),q(&d.attribute)).unwrap();
        } else if let Some(t) = target(a) {
            let child = names
                .get(t)
                .ok_or_else(|| fail(id, &a.name, "unknown model reference"))?;
            writeln!(
                out,
                "{} => strict_each(x,&|p|strict_{child}(p,id))?,",
                q(&a.name)
            )
            .unwrap();
        } else if matches!(
            a.value_type,
            TypeRef::Builtin {
                name: BuiltinType::Hash
            }
        ) {
            writeln!(out, "{} => neutral_numbers(x,id)?,", q(&a.name)).unwrap();
        }
    }
    out.push_str("_ => no_loose(x,id)?, } } Ok(()) }\n");
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn emit_keyed(
    out: &mut String,
    id: &str,
    parent: &str,
    k: &Keyed<'_>,
    names: &BTreeMap<String, String>,
    has_hash: bool,
    flavor: KeyFlavor,
    hooked: bool,
    bundle: &Bundle,
    bindings: &TypeBindings,
) -> ContractResult<()> {
    if let Some(members) = k.members() {
        for member in members {
            let ident = crate::generator::member_identifier(&member.attribute.name);
            emit_keyed_pair(
                out,
                id,
                parent,
                &format!("unkey_{parent}_{ident}"),
                &format!("key_{parent}_{ident}"),
                member.attribute,
                member.child,
                &member.paths,
                names,
                has_hash,
                flavor,
                hooked,
                bundle,
                bindings,
            )?;
        }
        return Ok(());
    }
    emit_keyed_pair(
        out,
        id,
        parent,
        &format!("unkey_{parent}"),
        &format!("key_{parent}"),
        k.attribute,
        k.child,
        &k.paths,
        names,
        has_hash,
        flavor,
        hooked,
        bundle,
        bindings,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_keyed_pair(
    out: &mut String,
    id: &str,
    parent: &str,
    unkey_name: &str,
    key_name: &str,
    attribute: &Attribute,
    child_model: &ModelDocument,
    paths: &BTreeMap<String, Path>,
    names: &BTreeMap<String, String>,
    has_hash: bool,
    flavor: KeyFlavor,
    hooked: bool,
    bundle: &Bundle,
    bindings: &TypeBindings,
) -> ContractResult<()> {
    let _ = parent;
    let _ = attribute;
    let child = names.get(target(attribute).unwrap()).unwrap();
    let key = paths
        .iter()
        .find(|(_, p)| matches!(p, Path::Key))
        .unwrap()
        .0;
    let keyonly = paths.len() == 1;
    let cx_params = if hooked { "<S,H:JsonHooks<S>>" } else { "" };
    let cx_arg_decl = if hooked {
        ",cx:&mut JsonCx<'_,S,H>"
    } else {
        ""
    };
    let cx_args = if hooked { ",cx" } else { "" };
    let with_suffix = if hooked { "_with" } else { "" };
    writeln!(out,"#[allow(non_snake_case, unused_variables)]\nfn {unkey_name}{cx_params}(input:Value{cx_arg_decl},ruby:bool)->ContractResult<Value>{{let input=object(input,{})?;let mut items=Vec::new();for (key,body)in input{{",q(id)).unwrap();
    if keyonly {
        if flavor.toml() {
            writeln!(
                out,
                "lutaml_rs::toml_rt::reject_datetime(&body,{},&key,{},!body.is_object())?;",
                q(id),
                q(target(attribute).unwrap())
            )
            .unwrap();
        }
        writeln!(
            out,
            "let mut item=object(decode_{child}{with_suffix}(body{cx_args},ruby)?,{})?;",
            q(id)
        )
        .unwrap();
    } else {
        out.push_str("let mut item=Map::new();\n");
        if has_hash || flavor.toml() {
            let mut keep = Vec::new();
            for path in paths.values() {
                match path {
                    Path::Key => {}
                    Path::Value => keep.push("&[][..]".to_owned()),
                    Path::Members(path) => keep.push(format!("&{}[..]", path_expr(path))),
                }
            }
            let keep = keep.join(",");
            if flavor.toml() {
                writeln!(
                    out,
                    "lutaml_rs::toml_rt::reject_unmapped_datetime(&body,&[{keep}],{},&key)?;",
                    q(id)
                )
                .unwrap();
            }
            if has_hash {
                writeln!(out, "no_loose_except(&body,&[{keep}],{})?;", q(id)).unwrap();
            }
        }
        for (member, path) in paths {
            match path {
                Path::Key => {}
                Path::Value => {
                    writeln!(out, "item.insert({}.into(),body.clone());", q(member)).unwrap();
                }
                Path::Members(path) => {
                    writeln!(
                        out,
                        "if let Some(v)=get_path(&body,{}){{item.insert({}.into(),v);}}",
                        path_expr(path),
                        q(member)
                    )
                    .unwrap();
                }
            }
        }
    }
    writeln!(out, "item.insert({}.into(),Value::String(key));", q(key)).unwrap();
    if keyonly {
        out.push_str("items.push(Value::Object(item));\n");
    } else {
        writeln!(
            out,
            "items.push(hydrate_{child}{with_suffix}(item{cx_args},ruby)?);"
        )
        .unwrap();
    }
    out.push_str("}Ok(Value::Array(items))}\n");
    writeln!(out,"#[allow(non_snake_case, unused_variables)]\nfn {key_name}{cx_params}(input:Value{cx_arg_decl},ruby:bool)->ContractResult<Value>{{let _ = ruby;let items=input.as_array().ok_or_else(||failure(ErrorReason::InvalidDocument,{}, {}, \"/output\", \"keyed collection requires array\"))?;let mut result=Map::new();for item in items{{let mut item=object(item.clone(),{})?;let key=item.remove({}).and_then(|v|v.as_str().map(str::to_owned)).ok_or_else(||failure(ErrorReason::InvalidDocument,{}, {}, \"/output\", \"key member requires string\"))?;",q(id),q(&attribute.name),q(id),q(key),q(id),q(key)).unwrap();
    if keyonly {
        let key_rule = rules(child_model).into_iter().find(|rule| rule.to == *key);
        if let Some(wire_key) = key_rule.and_then(|rule| rule.key.into_iter().next()) {
            // The map key is supplied by the envelope, not by the child body.
            writeln!(out, "let mut body=encode_{child}{with_suffix}(Value::Object(item){cx_args},ruby)?; if ruby {{ if let Value::Object(body)=&mut body {{ body.remove({}); }} }}", q(&wire_key)).unwrap();
        } else {
            writeln!(
                out,
                "let body=encode_{child}{with_suffix}(Value::Object(item){cx_args},ruby)?;"
            )
            .unwrap();
        }
    } else {
        out.push_str("let mut body=Value::Null; let mut has_value=false;\n");
        for (member_name, path) in paths {
            if matches!(path, Path::Key) {
                continue;
            }
            let a = child_model
                .attributes
                .iter()
                .find(|a| &a.name == member_name)
                .unwrap();
            writeln!(out, "if let Some(mut v)=item.remove({}){{", q(member_name)).unwrap();
            member_emit(out, a, id, names, hooked, bundle, bindings, flavor)?;
            if matches!(path, Path::Value) {
                out.push_str("has_value=true;\n");
            }
            let path = match path {
                Path::Value => Vec::new(),
                Path::Members(v) => v.clone(),
                Path::Key => unreachable!(),
            };
            writeln!(
                out,
                "put_path(&mut body,{},v,{})?;}}",
                path_expr(&path),
                q(id)
            )
            .unwrap();
        }
        out.push_str("if !has_value && body.is_null(){body=Value::Object(Map::new());}\n");
    }
    writeln!(out,"if result.insert(key,body).is_some(){{return Err(failure(ErrorReason::InvalidDocument,{}, {}, \"/output\", \"duplicate collection key\"));}}}}Ok(Value::Object(result))}}",q(id),q(&attribute.name)).unwrap();
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn member_emit(
    out: &mut String,
    a: &Attribute,
    id: &str,
    names: &BTreeMap<String, String>,
    hooked: bool,
    bundle: &Bundle,
    bindings: &TypeBindings,
    flavor: KeyFlavor,
) -> ContractResult<()> {
    member(out, a, id, names, true, hooked, bundle, bindings, flavor)
}

fn emit_toml_datetime(out: &mut String, a: &Attribute, id: &str, bindings: &TypeBindings) {
    let (declared, kind, codec) = match &a.value_type {
        TypeRef::Builtin { name } => {
            let kind = match name {
                BuiltinType::DateTimeWithTimezone => Some("offset datetime"),
                BuiltinType::DateTime => Some("local datetime"),
                BuiltinType::Date => Some("local date"),
                BuiltinType::TimeWithoutDate => Some("local time"),
                _ => None,
            };
            let declared = serde_json::to_value(name).unwrap();
            let codec = crate::generator::builtin_binding(name, bindings)
                .and_then(TypeBinding::xml_codec_module);
            (declared.as_str().unwrap().to_owned(), kind, codec)
        }
        TypeRef::Model { id } | TypeRef::Value { id } => (id.clone(), None, None),
        TypeRef::Union { .. } => (a.name.clone(), None, None),
    };
    let collection = q(&format!("collection of {declared}"));
    let (id, field, declared) = (q(id), q(&a.name), q(&declared));
    let nested = if target(a).is_none() {
        "true"
    } else {
        "!value.is_object()"
    };
    let statement = match (kind, codec) {
        (Some(kind), Some(codec)) => format!(
            "lutaml_rs::toml_rt::bind_datetime(value,{id},{field},{declared},{},{codec}::parse)?;",
            q(kind)
        ),
        (Some(kind), None) => format!(
            "lutaml_rs::toml_rt::require_datetime_binding(value,{id},{field},{declared},{})?;",
            q(kind)
        ),
        _ => {
            format!("lutaml_rs::toml_rt::reject_datetime(value,{id},{field},{declared},{nested})?;")
        }
    };
    match a.collection {
        Collection::Scalar(_) => writeln!(out, "{{let value=&mut v;{statement}}}").unwrap(),
        Collection::Bounded { .. } => {
            writeln!(out, "lutaml_rs::toml_rt::reject_datetime(&v,{id},{field},{collection},false)?; if let Value::Array(items)=&mut v {{for value in items{{{statement}}}}} else {{lutaml_rs::toml_rt::reject_datetime(&v,{id},{field},{collection},true)?;}}").unwrap();
        }
    }
}

#[cfg(feature = "toml")]
#[allow(dead_code)] // Some integration tests include this source directly.
pub(crate) fn generate_toml_codecs(
    bundle: &Bundle,
    bindings: &TypeBindings,
) -> ContractResult<SourceMap> {
    let mut projection = bundle.clone();
    for (id, model) in &mut projection.models {
        model.mappings.json = model.mappings.toml.clone();
        if !hook_methods(&rules(model)).is_empty() {
            return Err(lutaml_rs::toml_rt::toml_error(fail(
                id,
                "",
                "TOML mapping hooks are unsupported",
            )));
        }
    }
    let mut sources = RustJsonEmitter::generate_key_codecs(&projection, bindings, KeyFlavor::Toml)
        .map_err(lutaml_rs::toml_rt::toml_error)?;
    let mapped = sources.remove("json_codecs.rs").expect("key codec source");
    let mut source = format!(
        "#[allow(unused_imports)]\nuse super::{{contracts, models, values}};\n\
         #[allow(dead_code)]\nmod mapping {{\n{mapped}\n}}\n\
         use contracts::ContractResult;\nuse models::*;\nuse lutaml_rs::toml_rt as toml;\n"
    );
    for (id, name) in crate::generator::model_names(bundle)? {
        if bundle.models[&id].mappings.toml.is_none() {
            continue;
        }
        let mut projections = String::new();
        for attribute in &bundle.models[&id].attributes {
            let helper = match &attribute.value_type {
                TypeRef::Builtin {
                    name: BuiltinType::Time,
                } => "ruby_time_toml_text",
                TypeRef::Builtin {
                    name: BuiltinType::TimeWithoutDate,
                } => "ruby_time_without_date_toml_text",
                _ => continue,
            };
            let key = q(&attribute.name);
            writeln!(
                projections,
                "            if let Some(serde_json::Value::String(text)) = map.get_mut({key}) {{ if let Some(projected) = lutaml_rs::values::lexical::{helper}(text) {{ *text = projected; }} }}"
            )
            .unwrap();
        }
        let id = q(&id);
        let projection = if projections.is_empty() {
            String::new()
        } else {
            format!(
                "let projected = serde_json::from_str::<serde_json::Value>(&wire).ok().and_then(|value| {{\n        let serde_json::Value::Object(mut map) = value else {{ return None; }};\n{projections}        serde_json::to_string(&serde_json::Value::Object(map)).ok()\n    }});\n    let wire = projected.unwrap_or(wire);"
            )
        };
        writeln!(
            source,
            r#"
#[allow(non_snake_case)]
pub fn read_{name}_toml(input: &str) -> ContractResult<{name}> {{
    let wire = toml::parse(input, {id})?;
    mapping::read_{name}_json_ruby(&wire.to_string()).map_err(toml::toml_error)
}}
#[allow(non_snake_case)]
pub fn write_{name}_toml(model: &{name}) -> ContractResult<String> {{
    let wire = mapping::write_{name}_json_ruby(model).map_err(toml::toml_error)?;
    {projection}
    toml::dump(&wire, {id})
}}
#[allow(non_snake_case)]
pub fn write_{name}_toml_to<W: std::io::Write>(model: &{name}, writer: W) -> ContractResult<W> {{
    let wire = mapping::write_{name}_json_ruby(model).map_err(toml::toml_error)?;
    {projection}
    toml::dump_to(&wire, {id}, writer)
}}
"#
        )
        .unwrap();
    }
    Ok(SourceMap::from([("toml_codecs.rs".into(), source)]))
}
