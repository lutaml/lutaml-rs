use super::defaults::typed_value;
use super::*;
use std::collections::BTreeMap;

pub(super) fn bundle(n: &Node) -> ContractResult<Option<Node>> {
    for (key, clause) in [
        (
            "runtime_register",
            &crate::capability::MODEL_RUNTIME_REGISTER,
        ),
        (
            "namespace_binding",
            &crate::capability::MODEL_NAMESPACE_BINDING,
        ),
    ] {
        if n.get(key).is_some() {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                &pointer("", key),
                crate::capability::clause_detail(
                    clause,
                    "Ruby runtime registration and namespace objects cannot be compiled",
                ),
            ));
        }
    }
    keys(
        n,
        &[
            "lml_bundle",
            "roots",
            "models",
            "value_types",
            "capabilities",
            "provenance",
            "type_substitutions",
        ],
        "",
    )?;
    if field(n, "lml_bundle", "")?.integer() != Some(1) {
        return Err(failure(
            ErrorReason::UnsupportedVersion,
            "/lml_bundle",
            "unsupported bundle version",
        ));
    }
    let roots = field(n, "roots", "")?;
    strings(roots, "/roots", true)?;
    let models = field(n, "models", "")?;
    object(models, "/models")?;
    let values = field(n, "value_types", "")?;
    object(values, "/value_types")?;
    let caps = field(n, "capabilities", "")?;
    strings(caps, "/capabilities", true)?;
    if let Some(p) = n.get("provenance") {
        object(p, "/provenance")?;
    }
    for (id, value) in values.object().unwrap() {
        value_type(value, &pointer("/value_types", id))?;
    }
    for (id, m) in models.object().unwrap() {
        model(m, Some(id), &pointer("/models", id)).map_err(|mut e| {
            e.model_id = Some(id.clone());
            e.klass = m.get("model").and_then(Node::string).map(str::to_owned);
            e
        })?;
    }
    let resolved = resolve_substitutions(n, models)?;
    let n = resolved.as_ref().unwrap_or(n);
    let models = n.get("models").unwrap();
    for (id, m) in models.object().unwrap() {
        let at = pointer("/models", id);
        let result = (|| {
            for (i, attr) in m
                .get("attributes")
                .unwrap()
                .array()
                .unwrap()
                .iter()
                .enumerate()
            {
                let loc = format!("{at}/attributes/{i}");
                validate_refs(attr, n, &loc).map_err(|mut e| {
                    e.attribute = attr.get("name").and_then(Node::string).map(str::to_owned);
                    e
                })?;
            }
            if m.get("choices").is_some()
                && !caps
                    .array()
                    .unwrap()
                    .iter()
                    .any(|c| c.string() == Some("model.choices.v1"))
            {
                return Err(failure(
                    ErrorReason::CapabilityMissing,
                    &pointer(&at, "choices"),
                    "model.choices.v1 capability required",
                ));
            }
            if let Some(evolution) = m.get("evolution") {
                target(
                    models,
                    evolution.get("from").unwrap().string().unwrap(),
                    &format!("{at}/evolution/from"),
                )?;
            }
            for (format, mapping) in m.get("mappings").and_then(Node::object).unwrap_or(&[]) {
                if !caps
                    .array()
                    .unwrap()
                    .iter()
                    .any(|cap| cap.string() == Some(format))
                {
                    return Err(failure(
                        ErrorReason::CapabilityMissing,
                        &pointer(&format!("{at}/mappings"), format),
                        "mapping format absent from capabilities",
                    ));
                }
                for key in ["rules", "sequence"] {
                    if let Some(rules) = mapping.get(key).and_then(Node::array) {
                        for (i, rule) in rules.iter().enumerate() {
                            rule_refs(rule, n, &format!("{at}/mappings/{format}/{key}/{i}"))?;
                        }
                    }
                }
            }
            Ok(())
        })();
        result.map_err(|mut e: Box<crate::contracts::ContractError>| {
            e.model_id = Some(id.clone());
            e.klass = m.get("model").and_then(Node::string).map(str::to_owned);
            e
        })?;
    }
    for (i, root) in roots.array().unwrap().iter().enumerate() {
        target(models, root.string().unwrap(), &format!("/roots/{i}"))?;
    }
    Ok(resolved)
}

// Substitutions bind model references in a single effective register. Roots
// remain explicit entry points, and defaults and other user data are untouched.
fn resolve_substitutions(bundle: &Node, models: &Node) -> ContractResult<Option<Node>> {
    let Some(table) = bundle.get("type_substitutions") else {
        return Ok(None);
    };
    let mut resolved = BTreeMap::new();
    for (source, value) in object(table, "/type_substitutions")? {
        let at = pointer("/type_substitutions", source);
        let replacement = value.string().ok_or_else(|| {
            failure(
                ErrorReason::UnsupportedType,
                &at,
                "expected a static model ID",
            )
        })?;
        target(models, source, &at)?;
        target(models, replacement, &at)?;
        if source.rsplit_once('@').map(|(_, reg)| reg)
            != replacement.rsplit_once('@').map(|(_, reg)| reg)
        {
            return Err(invalid(&at, "substitution must stay in the same register"));
        }
        resolved.insert(source.as_str(), replacement);
    }

    let mut graph = bundle.clone();
    if let Node::Object(fields) = &mut graph {
        fields.retain(|(key, _)| key != "type_substitutions");
    }
    if let Some(Node::Object(documents)) = member_mut(&mut graph, "models") {
        for (_, model) in documents {
            if let Some(Node::Array(attributes)) = member_mut(model, "attributes") {
                for attribute in attributes {
                    if let Some(typ) = member_mut(attribute, "type") {
                        resolve_type_ref(typ, &resolved);
                    }
                    resolve_discriminators(attribute, &resolved);
                }
            }
            if let Some(Node::Object(mappings)) = member_mut(model, "mappings") {
                for (_, mapping) in mappings {
                    for key in ["rules", "sequence"] {
                        if let Some(Node::Array(rules)) = member_mut(mapping, key) {
                            for rule in rules {
                                resolve_discriminators(rule, &resolved);
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(Some(graph))
}

fn member_mut<'a>(node: &'a mut Node, key: &str) -> Option<&'a mut Node> {
    let Node::Object(fields) = node else {
        return None;
    };
    fields
        .iter_mut()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn replace_id(id: &mut Node, resolved: &BTreeMap<&str, &str>) {
    if let Some(replacement) = id.string().and_then(|id| resolved.get(id)) {
        *id = Node::String((*replacement).into());
    }
}

fn resolve_type_ref(typ: &mut Node, resolved: &BTreeMap<&str, &str>) {
    match typ.get("kind").and_then(Node::string) {
        Some("model") => {
            if let Some(id) = member_mut(typ, "id") {
                replace_id(id, resolved);
            }
        }
        Some("union") => {
            if let Some(Node::Array(members)) = member_mut(typ, "members") {
                for member in members {
                    resolve_type_ref(member, resolved);
                }
            }
        }
        _ => {}
    }
}

fn resolve_discriminators(node: &mut Node, resolved: &BTreeMap<&str, &str>) {
    if let Some(discriminator) = member_mut(node, "discriminator") {
        if let Some(Node::Object(cases)) = member_mut(discriminator, "cases") {
            for (_, id) in cases {
                replace_id(id, resolved);
            }
        }
    }
    if let Some(Node::Array(members)) = member_mut(node, "members") {
        for member in members {
            resolve_discriminators(member, resolved);
        }
    }
}
pub(super) fn target(models: &Node, id: &str, at: &str) -> ContractResult<()> {
    if models.get(id).is_none() {
        return Err(failure(
            ErrorReason::DanglingReference,
            at,
            format!("unknown target {id}"),
        ));
    }
    Ok(())
}
pub(super) fn discriminator(n: &Node, at: &str) -> ContractResult<()> {
    keys(n, &["attribute", "cases"], at)?;
    text(n, "attribute", at)?;
    let cases = field(n, "cases", at)?;
    if object(cases, &pointer(at, "cases"))?.is_empty() {
        return Err(failure(
            ErrorReason::UnknownDiscriminator,
            at,
            "empty discriminator cases",
        ));
    }
    for (wire, id) in cases.object().unwrap() {
        if wire.is_empty() {
            return Err(failure(
                ErrorReason::UnknownDiscriminator,
                at,
                "empty discriminator wire value",
            ));
        }
        string(id, &pointer(&pointer(at, "cases"), wire))?;
    }
    Ok(())
}
pub(super) fn discriminator_refs(n: &Node, bundle: &Node, at: &str) -> ContractResult<()> {
    discriminator(n, at)?;
    for (wire, id) in n.get("cases").unwrap().object().unwrap() {
        target(
            bundle.get("models").unwrap(),
            id.string().unwrap(),
            &pointer(&pointer(at, "cases"), wire),
        )?;
        let target = bundle
            .get("models")
            .unwrap()
            .get(id.string().unwrap())
            .unwrap();
        let member = n.get("attribute").unwrap().string().unwrap();
        let declared = target
            .get("attributes")
            .and_then(Node::array)
            .is_some_and(|attrs| {
                attrs
                    .iter()
                    .any(|attr| attr.get("name").and_then(Node::string) == Some(member))
            })
            || target
                .get("mappings")
                .and_then(Node::object)
                .is_some_and(|mappings| {
                    mappings.iter().any(|(format, mapping)| {
                        matches!(
                            format.as_str(),
                            "json" | "yaml" | "toml" | "hash" | "jsonl" | "yamls"
                        ) && mapping
                            .get("rules")
                            .and_then(Node::array)
                            .is_some_and(|rules| {
                                rules.iter().any(|rule| {
                                    rule.get("key").and_then(Node::array).is_some_and(|keys| {
                                        keys.iter().any(|key| key.string() == Some(member))
                                    }) && rule.get("to").and_then(Node::string).is_some_and(|to| {
                                        target.get("attributes").and_then(Node::array).is_some_and(
                                            |attrs| {
                                                attrs.iter().any(|attr| {
                                                    attr.get("name").and_then(Node::string)
                                                        == Some(to)
                                                })
                                            },
                                        )
                                    })
                                })
                            })
                    })
                });
        if !declared {
            return Err(failure(
                ErrorReason::UnknownDiscriminator,
                at,
                "discriminator attribute absent on case model",
            ));
        }
    }
    Ok(())
}
pub(super) fn validate_refs(attr: &Node, bundle: &Node, at: &str) -> ContractResult<()> {
    let typ = attr.get("type").unwrap();
    let kind = typ.get("kind").unwrap().string().unwrap();
    if kind == "model" {
        target(
            bundle.get("models").unwrap(),
            typ.get("id").unwrap().string().unwrap(),
            &format!("{at}/type/id"),
        )?;
    }
    if let Some(facets_node) = attr.get("facets") {
        use crate::contracts::{BuiltinType, NeutralValue};
        let base_name = match kind {
            "builtin" => Some(typ.get("name").unwrap().string().unwrap().to_owned()),
            "value" => {
                let id = typ.get("id").unwrap().string().unwrap();
                let definition = bundle
                    .get("value_types")
                    .and_then(|values| values.get(id))
                    .ok_or_else(|| {
                        failure(
                            ErrorReason::DanglingReference,
                            &format!("{at}/type/id"),
                            "unknown value type",
                        )
                    })?;
                definition
                    .get("base")
                    .and_then(Node::string)
                    .map(str::to_owned)
            }
            _ => None,
        };
        let Some(base_name) = base_name else {
            return Err(invalid(
                &format!("{at}/facets"),
                "attribute facets require a scalar type",
            ));
        };
        let base =
            serde_json::from_value::<BuiltinType>(serde_json::Value::String(base_name.clone()))
                .map_err(|_| invalid(&format!("{at}/type"), "unknown builtin facet base"))?;
        if facets_node.object().is_none() {
            return Err(invalid(&format!("{at}/facets"), "facets must be an object"));
        }
        let facets_value = serde_json::to_value(facets_node)
            .map_err(|error| invalid(&format!("{at}/facets"), error.to_string()))?;
        let raw: BTreeMap<String, NeutralValue> = serde_json::from_value(facets_value)
            .map_err(|error| invalid(&format!("{at}/facets"), error.to_string()))?;
        if raw.contains_key("pattern") && !(kind == "builtin" && base_name == "string") {
            return Err(invalid(
                &format!("{at}/facets/pattern"),
                "the Layer-1 `pattern` option is only allowed for :string type",
            ));
        }
        let mut facets = crate::values::declaration_facets::PortableFacets::for_attribute(
            &raw,
            at,
            Some(&base),
        )?;
        if kind == "value" {
            let value_id = typ.get("id").unwrap().string().unwrap();
            let definition = bundle
                .get("value_types")
                .and_then(|values| values.get(value_id))
                .ok_or_else(|| {
                    failure(
                        ErrorReason::DanglingReference,
                        &format!("{at}/type/id"),
                        "unknown value type",
                    )
                })?;
            let type_facets_value = serde_json::to_value(definition.get("facets").unwrap())
                .map_err(|error| invalid(&format!("{at}/facets"), error.to_string()))?;
            let type_facets_raw: BTreeMap<String, NeutralValue> =
                serde_json::from_value(type_facets_value)
                    .map_err(|error| invalid(&format!("{at}/facets"), error.to_string()))?;
            let type_facets = crate::values::declaration_facets::PortableFacets::parse_with_base(
                &type_facets_raw,
                &format!("/value_types/{value_id}"),
                Some(&base),
            )?;
            facets = facets.merged(&type_facets, Some(&base), at)?;
        }
        if let Some(default) = attr.get("default").and_then(|d| d.get("value")) {
            if default != &Node::Null {
                let single = attr
                    .get("collection")
                    .is_none_or(|collection| collection == &Node::Bool(false));
                let items: Vec<&Node> = if single {
                    vec![default]
                } else {
                    match default.array() {
                        Some(items) => items.iter().collect(),
                        None => vec![default],
                    }
                };
                for (index, item) in items.iter().enumerate() {
                    let neutral_value = serde_json::to_value(*item)
                        .map_err(|error| invalid(&format!("{at}/default"), error.to_string()))?;
                    let neutral: NeutralValue = serde_json::from_value(neutral_value)
                        .map_err(|error| invalid(&format!("{at}/default"), error.to_string()))?;
                    if let Some(problem) = facets.default_violation_with_base(&neutral, Some(&base))
                    {
                        let location = if single {
                            format!("{at}/default/value")
                        } else {
                            format!("{at}/default/value/{index}")
                        };
                        return Err(failure(
                            ErrorReason::NonSerializableDefault,
                            &location,
                            format!("attribute default {problem}"),
                        ));
                    }
                }
            }
        }
    }
    if kind == "union" {
        for (index, member) in typ
            .get("members")
            .unwrap()
            .array()
            .unwrap()
            .iter()
            .enumerate()
        {
            if member.get("kind").and_then(Node::string) == Some("model") {
                target(
                    bundle.get("models").unwrap(),
                    member.get("id").unwrap().string().unwrap(),
                    &format!("{at}/type/members/{index}/id"),
                )?;
            }
        }
    }
    if let Some(sort) = attr.get("collection").and_then(|c| c.get("sort")) {
        if kind != "model" {
            return Err(invalid(
                &format!("{at}/collection/sort/by"),
                "sort key must name a scalar string, token, or integer member",
            ));
        }
        let model = bundle
            .get("models")
            .unwrap()
            .get(typ.get("id").unwrap().string().unwrap())
            .unwrap();
        let by = sort.get("by").unwrap().string();
        let key = model
            .get("attributes")
            .unwrap()
            .array()
            .unwrap()
            .iter()
            .find(|key| key.get("name").and_then(Node::string) == by);
        let supported = key.is_some_and(|key| {
            let typ = key.get("type").unwrap();
            key.get("collection")
                .is_none_or(|c| c == &Node::Bool(false))
                && key.get("values").is_none()
                && typ.get("kind").and_then(Node::string) == Some("builtin")
                && typ.get("name").and_then(Node::string).is_some_and(|name| {
                    matches!(name, "string" | "token") || INTEGER_BUILTINS.contains(&name)
                })
        });
        if !supported {
            return Err(invalid(
                &format!("{at}/collection/sort/by"),
                "sort key must name a scalar string, token, or integer member",
            ));
        }
    }
    if kind == "value" {
        let id = typ.get("id").unwrap().string().unwrap();
        let def = bundle.get("value_types").unwrap().get(id).ok_or_else(|| {
            failure(
                ErrorReason::DanglingReference,
                &format!("{at}/type/id"),
                "unknown value type",
            )
        })?;
        let base = Node::Object(vec![
            ("kind".into(), Node::String("builtin".into())),
            ("name".into(), def.get("base").unwrap().clone()),
        ]);
        if let Some(value) = attr.get("default").and_then(|d| d.get("value")) {
            if let Some(items) = value.array().filter(|_| {
                attr.get("collection")
                    .is_some_and(|v| v != &Node::Bool(false))
            }) {
                for (i, item) in items.iter().enumerate() {
                    typed_value(item, &base, &format!("{at}/default/value/{i}"))?;
                }
            } else {
                typed_value(value, &base, &format!("{at}/default/value"))?;
            }
        }
        if let Some(values) = attr.get("values") {
            for (i, value) in values.array().unwrap().iter().enumerate() {
                super::defaults::enum_value(value, &base, &format!("{at}/values/{i}"))?;
            }
        }
    }
    if let Some(value) = attr.get("default").and_then(|d| d.get("value")) {
        validate_member(value, attr, bundle, &format!("{at}/default/value"))?;
    }
    if let Some(d) = attr.get("discriminator") {
        discriminator_refs(d, bundle, &pointer(at, "discriminator"))?;
    }
    if let Some(members) = attr.get("scalar_members").and_then(Node::array) {
        for (index, member) in members.iter().enumerate() {
            if member.get("kind").and_then(Node::string) == Some("value") {
                let id = member.get("id").and_then(Node::string).unwrap_or_default();
                if bundle
                    .get("value_types")
                    .and_then(|types| types.get(id))
                    .is_none()
                {
                    return Err(failure(
                        ErrorReason::DanglingReference,
                        &format!("{at}/scalar_members/{index}/id"),
                        "unknown value type",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn rule_refs(rule: &Node, bundle: &Node, at: &str) -> ContractResult<()> {
    if let Some(d) = rule.get("discriminator") {
        discriminator_refs(d, bundle, &pointer(at, "discriminator"))?;
    }
    if let Some(members) = rule.get("members").and_then(Node::array) {
        for (i, member) in members.iter().enumerate() {
            rule_refs(member, bundle, &format!("{at}/members/{i}"))?;
        }
    }
    Ok(())
}
