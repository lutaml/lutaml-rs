//! Compile portable declarations into the native KV plan graph and run the
//! existing frame-stack executor (hydrate → emit) over them.
//!
//! The plan compiler consumes the portable declaration form (`lml_bundle`
//! v2 documents): every model's key-value mapping rules become `scalar` or
//! `model` rows, with defaults, collection bounds, render policies, custom
//! hook slots and bound polymorphic `discriminator.cases`. JSON is the primary
//! wire; YAML and TOML use the same rule vocabulary. XML mappings are not
//! compiled into XML plan rows here (they continue through the compile-time
//! XML emitter).

use super::bindings::SerializationHooks;
use super::evolution;
use super::{
    failure, MaterializeOptions, MaterializedDeclaration, PortableDeclaration,
    VerifiedMaterialization,
};
use crate::contracts::*;
use crate::executor::{
    CustomCastFn, ExecutionError, Executor, FieldValue, HydratedDocument, HydratedModel,
    HydratedValue, ScalarValue,
};
use crate::host::HostBridge;
use crate::plan::{
    boxed_when_attribute, ChildMapPath, KvRow, Plan, PlanError, PlanFormat, PlanGraph,
    PolymorphicMap, RenderNil, ScalarType, XmlNamespaceForm, XmlRow, XmlRowKind,
};
use crate::value::Value as DocValue;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

fn plan_error(error: PlanError) -> Box<ContractError> {
    match error {
        PlanError::Refused(refusal) => execution_error(ExecutionError::Refusal(refusal)),
        other => failure(
            ErrorReason::UnsupportedMapping,
            None,
            None,
            "/plan",
            other.to_string(),
        ),
    }
}

pub(crate) fn execution_error(error: ExecutionError) -> Box<ContractError> {
    match error {
        ExecutionError::Plan(error) => match error {
            PlanError::Refused(refusal) => execution_error(ExecutionError::Refusal(refusal)),
            other => failure(
                ErrorReason::UnsupportedMapping,
                None,
                None,
                "/plan",
                other.to_string(),
            ),
        },
        ExecutionError::Refusal(refusal) => match refusal {
            crate::plan::Refusal::CustomMethod {
                plan,
                attribute,
                hook,
                ..
            } => {
                let mut err = failure(
                    ErrorReason::CustomSerialization,
                    Some(&plan),
                    (!attribute.is_empty()).then_some(attribute.as_str()),
                    "/output",
                    crate::capability::clause_detail(
                        &crate::capability::MODEL_CUSTOM_METHOD,
                        format!(
                            "the hand-written hook {hook} is not implemented; install it with implement_serialization"
                        ),
                    ),
                );
                err.rule = Some(hook);
                err
            }
            crate::plan::Refusal::CustomTypeWithoutBinding {
                plan,
                attribute,
                type_id,
                ..
            } => {
                let mut err = failure(
                    ErrorReason::MissingTypeBinding,
                    Some(&plan),
                    (!attribute.is_empty()).then_some(attribute.as_str()),
                    "/value_types",
                    format!("no trusted binding for {type_id}"),
                );
                err.rule = Some(type_id);
                err
            }
            crate::plan::Refusal::RuntimeValueMapOverride {
                plan, attribute, ..
            } => {
                let mut err = failure(
                    ErrorReason::UnsupportedMapping,
                    Some(&plan),
                    attribute.as_deref(),
                    "/plan",
                    crate::capability::clause_detail(
                        &crate::capability::MODEL_VALUE_MAP,
                        "runtime value_map override is refused",
                    ),
                );
                err.attribute = attribute;
                err
            }
            crate::plan::Refusal::UnsupportedShape { plan, detail, .. } => failure(
                ErrorReason::UnsupportedMapping,
                Some(&plan),
                None,
                "/plan",
                detail,
            ),
            crate::plan::Refusal::XmlRowNotSerializable { plan, row_kind, .. } => failure(
                ErrorReason::UnsupportedMapping,
                Some(&plan),
                None,
                "/plan",
                format!(
                    "xml row kind {} is not serialize-shaped",
                    row_kind.wire_name()
                ),
            ),
        },
        ExecutionError::UnknownPlan { plan_id } => failure(
            ErrorReason::DanglingReference,
            Some(&plan_id),
            None,
            "/plan",
            format!("unknown plan {plan_id}"),
        ),
        ExecutionError::UnsupportedFormat { plan_id, format } => failure(
            ErrorReason::UnsupportedFormat,
            Some(&plan_id),
            None,
            "/plan",
            crate::capability::clause_detail(
                &crate::capability::FORMAT_UNSUPPORTED,
                format!("format {format} is not executable here"),
            ),
        ),
        ExecutionError::LaneUnavailable { format, lane } => failure(
            ErrorReason::UnsupportedFormat,
            None,
            None,
            "/plan",
            format!("format {format}: lane {lane} is not enabled in this build"),
        ),
        ExecutionError::InvalidInput { detail } => {
            failure(ErrorReason::InvalidDocument, None, None, "/input", detail)
        }
        ExecutionError::NonObjectDocument { plan_id } => failure(
            ErrorReason::InvalidDocument,
            Some(&plan_id),
            None,
            "/input",
            "document must be an object",
        ),
        ExecutionError::Fallback { plan_id, detail } => failure(
            ErrorReason::UnsupportedMapping,
            Some(&plan_id),
            None,
            "/input",
            detail,
        ),
        ExecutionError::UnknownDiscriminator { plan_id, detail } => failure(
            ErrorReason::UnknownDiscriminator,
            Some(&plan_id),
            None,
            "/input",
            detail,
        ),
        ExecutionError::Cast {
            builtin,
            value,
            detail,
        } => failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            "/input",
            format!("cast to {builtin} failed for {value}: {detail}"),
        ),
        ExecutionError::CustomType { type_id, detail } => failure(
            ErrorReason::UnsupportedType,
            None,
            None,
            "/value_types",
            format!("custom type {type_id}: {detail}"),
        ),
        ExecutionError::UnsupportedRow { plan_id, detail } => failure(
            ErrorReason::UnsupportedMapping,
            Some(&plan_id),
            None,
            "/plan",
            detail,
        ),
        ExecutionError::CyclicModel { plan_id, model } => failure(
            ErrorReason::InvalidDocument,
            Some(&plan_id),
            None,
            "/input",
            format!("CyclicModelError: model {model} is reachable from itself"),
        ),
        ExecutionError::HostRefusal(refusal) => refusal.to_contract_error(),
    }
}

fn render_nil_from_rule(rule: &KeyRule) -> ContractResult<RenderNil> {
    let Some(policy) = &rule.render else {
        return Ok(RenderNil::Omit);
    };
    use crate::contracts::RenderAction as A;
    let name = |other: &str| -> ContractResult<RenderNil> {
        match other {
            "omit" | "omitted" => Ok(RenderNil::Omit),
            "nil" | "as_nil" => Ok(RenderNil::AsNil),
            "empty" | "as_empty" => Ok(RenderNil::AsEmpty),
            "blank" | "as_blank" => Ok(RenderNil::AsBlank),
            other => Err(failure(
                ErrorReason::UnsupportedMapping,
                None,
                None,
                "/mappings",
                format!("render policy {other} is not executable in the KV plan"),
            )),
        }
    };
    match &policy.nil {
        A::Absent | A::Omit | A::Boolean(false) => Ok(RenderNil::Omit),
        A::Nil | A::AsNil | A::Boolean(true) => Ok(RenderNil::AsNil),
        A::Blank | A::AsBlank => Ok(RenderNil::AsBlank),
        A::AsEmpty => Ok(RenderNil::AsEmpty),
        A::Other(other) => name(other),
    }
}

fn render_empty_from_rule(rule: &KeyRule) -> ContractResult<RenderNil> {
    let Some(policy) = &rule.render else {
        return Ok(RenderNil::Omit);
    };
    use crate::contracts::RenderAction as A;
    let name = |other: &str| -> ContractResult<RenderNil> {
        match other {
            "omit" | "omitted" => Ok(RenderNil::Omit),
            "nil" | "as_nil" => Ok(RenderNil::AsNil),
            "empty" | "as_empty" => Ok(RenderNil::AsEmpty),
            "blank" | "as_blank" => Ok(RenderNil::AsBlank),
            other => Err(failure(
                ErrorReason::UnsupportedMapping,
                None,
                None,
                "/mappings",
                format!("render policy {other} is not executable in the KV plan"),
            )),
        }
    };
    match &policy.empty {
        A::Absent | A::Omit | A::Boolean(false) => Ok(RenderNil::Omit),
        // `render_empty: true` means keep the empty value (`:as_empty`),
        // unlike `render_nil: true` (`:as_nil`).
        A::Boolean(true) => Ok(RenderNil::AsEmpty),
        A::Nil | A::AsNil => Ok(RenderNil::AsNil),
        A::Blank | A::AsBlank => Ok(RenderNil::AsBlank),
        A::AsEmpty => Ok(RenderNil::AsEmpty),
        A::Other(other) => name(other),
    }
}

/// Ruby's key-value and TOML mapping validators refuse two policy shapes:
/// key-value mappings have no `:as_blank`, and TOML cannot represent nil.
fn check_kv_render(
    id: &str,
    attribute: &str,
    format: PlanFormat,
    render_nil: RenderNil,
    render_empty: RenderNil,
) -> ContractResult<()> {
    if matches!(render_nil, RenderNil::AsBlank) || matches!(render_empty, RenderNil::AsBlank) {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            Some(attribute),
            "/mappings",
            ":as_blank is not supported for key-value mappings; use :as_empty to create explicit empty values",
        ));
    }
    if format == PlanFormat::Toml
        && (matches!(render_nil, RenderNil::AsNil) || matches!(render_empty, RenderNil::AsNil))
    {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            Some(attribute),
            "/mappings",
            "nil values are not supported in toml format",
        ));
    }
    Ok(())
}

fn default_rules(model: &ModelDocument) -> Vec<KeyRule> {
    model
        .attributes
        .iter()
        .map(|attribute| KeyRule {
            key: vec![attribute.name.clone()],
            to: attribute.name.clone(),
            ..Default::default()
        })
        .collect()
}

/// The key-value mapping a format compiles from. Separate derived-format
/// mappings (`mappings.jsonl`, `mappings.yamls`, `mappings.hash`) win when
/// declared; Ruby's JSONL, YAMLS and Hash transforms read their own mapping
/// first and fall back to the json/yaml twin.
fn mapping_for_format(model: &ModelDocument, format: PlanFormat) -> Option<&KeyMapping> {
    match format {
        PlanFormat::Json => model.mappings.json.as_ref(),
        PlanFormat::Jsonl => model
            .mappings
            .jsonl
            .as_deref()
            .or(model.mappings.json.as_ref()),
        PlanFormat::Hash => model
            .mappings
            .hash
            .as_deref()
            .or(model.mappings.json.as_ref()),
        PlanFormat::Yaml => model.mappings.yaml.as_ref(),
        PlanFormat::Yamls => model
            .mappings
            .yamls
            .as_deref()
            .or(model.mappings.yaml.as_ref()),
        PlanFormat::Toml => model.mappings.toml.as_ref(),
        _ => None,
    }
}

fn rules_for_format(model: &ModelDocument, format: PlanFormat) -> Vec<KeyRule> {
    let mapping = mapping_for_format(model, format);
    match mapping {
        Some(mapping) => mapping.rules.clone(),
        None => default_rules(model),
    }
}

fn xml_namespace_form(
    rule: &XmlRule,
    mapping: &XmlMapping,
    attribute: bool,
) -> Option<XmlNamespaceForm> {
    match &rule.namespace {
        Namespace::Unqualified => Some(XmlNamespaceForm::None),
        Namespace::Inherit => match &mapping.namespace {
            Namespace::Uri {
                uri,
                prefix,
                attribute_form_default,
                element_form_default,
                ..
            } if attribute => {
                if *attribute_form_default == Some(crate::contracts::XmlFormDefault::Qualified) {
                    Some(XmlNamespaceForm::Exact {
                        uri: uri.clone(),
                        prefix: prefix.clone(),
                    })
                } else {
                    None
                }
            }
            Namespace::Uri {
                uri,
                prefix,
                element_form_default,
                ..
            } => {
                if *element_form_default == Some(crate::contracts::XmlFormDefault::Unqualified) {
                    Some(XmlNamespaceForm::None)
                } else {
                    Some(XmlNamespaceForm::Exact {
                        uri: uri.clone(),
                        prefix: prefix.clone(),
                    })
                }
            }
            Namespace::Unqualified => Some(XmlNamespaceForm::None),
            Namespace::Inherit => None,
        },
        Namespace::Uri { uri, prefix, .. } => Some(XmlNamespaceForm::Exact {
            uri: uri.clone(),
            prefix: prefix.clone(),
        }),
    }
}

fn xml_rule_names(rule: &XmlRule) -> Vec<String> {
    let names = rule.name.clone().unwrap_or_default();
    if names.is_empty() {
        if rule.to.is_empty() {
            Vec::new()
        } else {
            vec![rule.to.clone()]
        }
    } else {
        names
    }
}

fn when_attribute_refusal(
    id: &str,
    attribute: &str,
    location: &str,
    detail: impl AsRef<str>,
) -> Box<ContractError> {
    failure(
        ErrorReason::UnsupportedMapping,
        Some(id),
        Some(attribute),
        location,
        crate::capability::clause_detail(&crate::capability::MODEL_WHEN_ATTRIBUTE, detail),
    )
}

fn rule_has_raw(rule: &XmlRule) -> bool {
    rule.raw.is_some()
        || rule
            .members
            .as_deref()
            .is_some_and(|members| members.iter().any(rule_has_raw))
}

fn rule_declares_when_attribute(rule: &XmlRule) -> bool {
    !rule.when_attribute().is_empty()
        || !rule.unmatched.is_drop()
        || rule
            .members
            .as_deref()
            .is_some_and(|members| members.iter().any(rule_declares_when_attribute))
}

/// Ruby's XML mapping validator refuses `render_nil: :as_empty` (the
/// `render_empty: :as_empty` spelling lowers to the natural empty policy and
/// is accepted). The LML v2 names travel unchanged, so the nil slot's
/// `as_empty` refuses with the Ruby message.
fn check_xml_render(
    id: &str,
    attribute: &str,
    render: Option<&RenderPolicy>,
) -> ContractResult<()> {
    use crate::contracts::RenderAction as A;
    let Some(policy) = render else {
        return Ok(());
    };
    let as_empty = matches!(&policy.nil, A::AsEmpty)
        || matches!(&policy.nil, A::Other(name) if name == "as_empty" || name == "empty");
    if as_empty {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            Some(attribute),
            "/mappings",
            ":as_empty is not supported for XML mappings. Use :as_blank instead to create blank XML elements.",
        ));
    }
    Ok(())
}

fn compile_xml_rules(
    id: &str,
    model: &ModelDocument,
    mapping: &XmlMapping,
    rules: &[XmlRule],
    rows: &mut Vec<XmlRow>,
    order_names: &mut Vec<String>,
) -> ContractResult<()> {
    for rule in rules {
        if matches!(rule.kind, XmlRuleKind::Sequence | XmlRuleKind::Choice) {
            if let Some(members) = &rule.members {
                let group_is_ordered = rule.kind == XmlRuleKind::Sequence;
                let before = order_names.len();
                compile_xml_rules(id, model, mapping, members, rows, order_names)?;
                if group_is_ordered && order_names.len() > before {
                    // Sequence members already contributed in declaration
                    // order; choice members keep their declaration order as
                    // the declared order metadata.
                }
            }
            continue;
        }
        if rule.kind == XmlRuleKind::AnyAttribute {
            if rule_declares_when_attribute(rule) {
                return Err(when_attribute_refusal(
                    id,
                    &rule.to,
                    "/mappings/xml",
                    "when_attribute applies only to XML element rules",
                ));
            }
            rows.push(XmlRow {
                kind: XmlRowKind::WildcardAny,
                attribute: (!rule.to.is_empty()).then(|| rule.to.clone()),
                ..XmlRow::default()
            });
            continue;
        }
        let names = xml_rule_names(rule);
        let is_attribute = rule.kind == XmlRuleKind::Attribute;
        let ns = xml_namespace_form(rule, mapping, is_attribute);
        if rule.kind == XmlRuleKind::Content {
            if rule_declares_when_attribute(rule) {
                return Err(when_attribute_refusal(
                    id,
                    &rule.to,
                    "/mappings/xml",
                    "when_attribute applies only to XML element rules",
                ));
            }
            let Some(attribute) = model.attributes.iter().find(|a| a.name == rule.to) else {
                return Err(failure(
                    ErrorReason::DanglingReference,
                    Some(id),
                    Some(&rule.to),
                    "/mappings/xml",
                    format!("content rule targets unknown attribute {}", rule.to),
                ));
            };
            let collection = !matches!(attribute.collection, Collection::Scalar(_));
            rows.push(XmlRow {
                kind: if collection {
                    XmlRowKind::Content
                } else {
                    XmlRowKind::ContentDeferred
                },
                attribute: Some(rule.to.clone()),
                spelling: names,
                value_type: None,
                cdata: rule.cdata,
                custom: rule.custom.clone(),
                ..XmlRow::default()
            });
            if let Some(name) = order_names.last_mut() {
                let _ = name;
            }
            continue;
        }
        let Some(attribute) = model.attributes.iter().find(|a| a.name == rule.to) else {
            return Err(failure(
                ErrorReason::DanglingReference,
                Some(id),
                (!rule.to.is_empty()).then_some(rule.to.as_str()),
                "/mappings/xml",
                format!("xml rule targets unknown attribute {}", rule.to),
            ));
        };
        if rule.to.is_empty() {
            if rule_declares_when_attribute(rule) {
                return Err(when_attribute_refusal(
                    id,
                    &rule.to,
                    "/mappings/xml",
                    "when_attribute applies only to XML element rules",
                ));
            }
            // Hook-only rule: keep a placeholder row so the refusal gate
            // reports the hook by name.
            rows.push(XmlRow {
                kind: XmlRowKind::CustomMethod,
                attribute: None,
                spelling: names,
                custom: rule.custom.clone(),
                ..XmlRow::default()
            });
            continue;
        }
        check_xml_render(id, &attribute.name, rule.render.as_ref())?;
        let collection = !matches!(attribute.collection, Collection::Scalar(_));
        if is_attribute {
            if rule_declares_when_attribute(rule) {
                return Err(when_attribute_refusal(
                    id,
                    &attribute.name,
                    "/mappings/xml",
                    "when_attribute applies only to XML element rules",
                ));
            }
            let value_type = match &attribute.value_type {
                TypeRef::Builtin { name } => Some(ScalarType::Builtin(name.clone())),
                TypeRef::Value { id } => Some(ScalarType::Custom(id.clone())),
                TypeRef::Model { .. } => None,
                TypeRef::Union { .. } => {
                    return Err(failure(
                        ErrorReason::UnsupportedType,
                        Some(id),
                        Some(&attribute.name),
                        "/mappings",
                        "union attributes have no compiled XML plan row",
                    ))
                }
            };
            rows.push(XmlRow {
                kind: XmlRowKind::Attribute,
                attribute: Some(attribute.name.clone()),
                spelling: names,
                value_type,
                ns,
                custom: rule.custom.clone(),
                cdata: rule.cdata,
                ..XmlRow::default()
            });
            continue;
        }
        if let Some(name) = names.first() {
            order_names.push(name.clone());
        }
        if rule
            .custom
            .as_ref()
            .is_some_and(|custom| custom.from.is_some() || custom.to.is_some())
        {
            rows.push(XmlRow {
                kind: XmlRowKind::CustomMethod,
                attribute: Some(attribute.name.clone()),
                spelling: names,
                value_type: None,
                ns,
                custom: rule.custom.clone(),
                cdata: rule.cdata,
                when_attribute: boxed_when_attribute(rule.when_attribute()),
                unmatched: rule.unmatched,
                ..XmlRow::default()
            });
            continue;
        }
        if rule.discriminator.is_some() || rule.polymorphic_map.is_some() {
            let base_plan = match &attribute.value_type {
                TypeRef::Model { id } => Some(id.clone()),
                _ => None,
            };
            rows.push(XmlRow {
                kind: XmlRowKind::Polymorphic,
                attribute: Some(attribute.name.clone()),
                spelling: names,
                ns,
                plan: base_plan,
                collection,
                cdata: rule.cdata,
                discriminator: rule.discriminator.clone().map(Box::new),
                when_attribute: boxed_when_attribute(rule.when_attribute()),
                unmatched: rule.unmatched,
                ..XmlRow::default()
            });
            continue;
        }
        match &attribute.value_type {
            TypeRef::Model { id: target } => {
                rows.push(XmlRow {
                    kind: XmlRowKind::Nested,
                    attribute: Some(attribute.name.clone()),
                    spelling: names,
                    plan: Some(target.clone()),
                    ns,
                    collection,
                    cdata: rule.cdata,
                    when_attribute: boxed_when_attribute(rule.when_attribute()),
                    unmatched: rule.unmatched,
                    ..XmlRow::default()
                });
            }
            TypeRef::Builtin { name } => {
                rows.push(XmlRow {
                    kind: if collection {
                        XmlRowKind::CollectionNative
                    } else {
                        XmlRowKind::Scalar
                    },
                    attribute: Some(attribute.name.clone()),
                    spelling: names,
                    value_type: Some(ScalarType::Builtin(name.clone())),
                    ns,
                    collection,
                    custom: rule.custom.clone(),
                    cdata: rule.cdata,
                    when_attribute: boxed_when_attribute(rule.when_attribute()),
                    unmatched: rule.unmatched,
                    ..XmlRow::default()
                });
            }
            TypeRef::Value { id: type_id } => {
                rows.push(XmlRow {
                    kind: if collection {
                        XmlRowKind::CollectionNative
                    } else {
                        XmlRowKind::Scalar
                    },
                    attribute: Some(attribute.name.clone()),
                    spelling: names,
                    value_type: Some(ScalarType::Custom(type_id.clone())),
                    ns,
                    collection,
                    custom: rule.custom.clone(),
                    cdata: rule.cdata,
                    when_attribute: boxed_when_attribute(rule.when_attribute()),
                    unmatched: rule.unmatched,
                    ..XmlRow::default()
                });
            }
            TypeRef::Union { .. } => {
                return Err(failure(
                    ErrorReason::UnsupportedType,
                    Some(id),
                    Some(&attribute.name),
                    "/mappings",
                    "union attributes have no compiled XML plan row",
                ))
            }
        }
    }
    Ok(())
}

fn compile_xml_model(id: &str, model: &ModelDocument) -> ContractResult<Plan> {
    let Some(mapping) = model.mappings.xml.as_ref() else {
        let rows: Vec<XmlRow> = model
            .attributes
            .iter()
            .map(|attribute| -> ContractResult<XmlRow> {
                let collection = !matches!(attribute.collection, Collection::Scalar(_));
                Ok(match &attribute.value_type {
                    TypeRef::Model { id } => XmlRow {
                        kind: XmlRowKind::Nested,
                        attribute: Some(attribute.name.clone()),
                        spelling: vec![attribute.name.clone()],
                        plan: Some(id.clone()),
                        collection,
                        ..XmlRow::default()
                    },
                    TypeRef::Builtin { name } => XmlRow {
                        kind: if collection {
                            XmlRowKind::CollectionNative
                        } else {
                            XmlRowKind::Scalar
                        },
                        attribute: Some(attribute.name.clone()),
                        spelling: vec![attribute.name.clone()],
                        value_type: Some(ScalarType::Builtin(name.clone())),
                        collection,
                        ..XmlRow::default()
                    },
                    TypeRef::Value { id } => XmlRow {
                        kind: if collection {
                            XmlRowKind::CollectionNative
                        } else {
                            XmlRowKind::Scalar
                        },
                        attribute: Some(attribute.name.clone()),
                        spelling: vec![attribute.name.clone()],
                        value_type: Some(ScalarType::Custom(id.clone())),
                        collection,
                        ..XmlRow::default()
                    },
                    TypeRef::Union { .. } => {
                        return Err(failure(
                            ErrorReason::UnsupportedType,
                            Some(id),
                            Some(&attribute.name),
                            "/mappings",
                            "union attributes have no compiled XML plan row",
                        ))
                    }
                })
            })
            .collect::<ContractResult<_>>()?;
        return Ok(Plan::xml(
            model.model.clone(),
            Some(model.register.clone()),
            rows,
            None,
        )
        .with_root(model.model.clone()));
    };
    let schema_location = matches!(
        &mapping.namespace,
        Namespace::Uri {
            schema_location: Some(location),
            ..
        } if !location.is_empty()
    );
    let has_raw = mapping.raw.is_some()
        || mapping.rules.iter().any(rule_has_raw)
        || mapping
            .sequence
            .as_deref()
            .is_some_and(|groups| groups.iter().any(rule_has_raw));
    if schema_location || has_raw || !mapping.processing_instructions.is_empty() {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            None,
            "/mappings/xml",
            crate::capability::clause_detail(
                &crate::capability::XML_PLAN_LANE,
                "the neutral XML plan lane cannot represent this XML mapping metadata",
            ),
        ));
    }
    let mut rows = Vec::new();
    let mut order_names = Vec::new();
    if mapping.sequence.as_deref().is_some_and(|groups| {
        groups.iter().any(rule_declares_when_attribute)
            || mapping.rules.iter().any(rule_declares_when_attribute)
    }) {
        return Err(when_attribute_refusal(
            id,
            "",
            "/mappings/xml",
            "sequence when_attribute interleaving has no portable plan",
        ));
    }
    compile_xml_rules(
        id,
        model,
        mapping,
        &mapping.rules,
        &mut rows,
        &mut order_names,
    )?;
    let order_names_len = order_names.len();
    if let Some(sequence) = &mapping.sequence {
        for group in sequence {
            compile_xml_rules(
                id,
                model,
                mapping,
                std::slice::from_ref(group),
                &mut rows,
                &mut order_names,
            )?;
        }
    }
    let ordered = mapping.ordered == Some(true)
        || mapping.mixed_content == Some(true)
        || mapping.sequence.is_some()
        || order_names.len() > order_names_len;
    let element_order = if ordered || mapping.sequence.is_some() {
        Some(order_names)
    } else {
        None
    };
    let root = mapping
        .root
        .as_ref()
        .map(|root| root.element.clone())
        .unwrap_or_else(|| model.model.clone());
    let mut plan = Plan::xml(
        model.model.clone(),
        Some(model.register.clone()),
        rows,
        element_order,
    )
    .with_root(root);
    if let Namespace::Uri { uri, prefix, .. } = &mapping.namespace {
        plan = plan.with_namespace(uri.clone(), prefix.clone());
    }
    if mapping.mixed_content == Some(true) {
        plan = plan.with_mixed_content(true);
    }
    plan.ordered = ordered.then_some(true);
    Ok(plan)
}

#[derive(Clone)]
struct KeyedDescriptor {
    mappings: BTreeMap<String, NeutralValue>,
    root: bool,
}

fn parse_child_map_path(
    id: &str,
    member: &str,
    spec: &NeutralValue,
) -> ContractResult<ChildMapPath> {
    let invalid = |detail: String| {
        failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            Some(member),
            "/mappings",
            detail,
        )
    };
    match spec {
        NeutralValue::String(text) if text == "key" => Ok(ChildMapPath::Key),
        NeutralValue::String(text) if text == "value" => Ok(ChildMapPath::Value),
        NeutralValue::String(text) if !text.is_empty() => {
            Ok(ChildMapPath::Path(vec![text.clone()]))
        }
        NeutralValue::Array(items) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    NeutralValue::String(part) if !part.is_empty() => parts.push(part.clone()),
                    _ => {
                        return Err(invalid(format!(
                            "keyed mapping {member} path must contain non-empty strings"
                        )))
                    }
                }
            }
            if parts.is_empty() {
                return Err(invalid(format!(
                    "keyed mapping {member} path must not be empty"
                )));
            }
            Ok(ChildMapPath::Path(parts))
        }
        _ => Err(invalid(format!(
            "keyed mapping {member} path must be key, value, a name, or a string array"
        ))),
    }
}

struct KeyedRowSpec<'a> {
    id: &'a str,
    bundle: &'a Bundle,
    format: PlanFormat,
    rule: &'a KeyRule,
    attribute: &'a Attribute,
    descriptor: &'a KeyedDescriptor,
    wire: String,
    render_nil: RenderNil,
    render_empty: RenderNil,
}

fn keyed_row(spec: KeyedRowSpec<'_>) -> ContractResult<KvRow> {
    let KeyedRowSpec {
        id,
        bundle,
        format,
        rule,
        attribute,
        descriptor,
        wire,
        render_nil,
        render_empty,
    } = spec;
    if !matches!(attribute.collection, Collection::Bounded { .. }) {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            Some(&attribute.name),
            "/mappings",
            "keyed mappings require a collection attribute",
        ));
    }
    let TypeRef::Model { id: target } = &attribute.value_type else {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            Some(&attribute.name),
            "/mappings",
            "keyed mappings require a model-typed collection",
        ));
    };
    if rule.discriminator.is_some()
        || attribute.discriminator.is_some()
        || !attribute.scalar_members().is_empty()
    {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            Some(&attribute.name),
            "/mappings",
            "keyed mappings cannot carry a discriminator or scalar members",
        ));
    }
    let child = bundle.models.get(target).ok_or_else(|| {
        failure(
            ErrorReason::DanglingReference,
            Some(id),
            Some(&attribute.name),
            "/mappings",
            format!("keyed mapping targets model {target} which is not in the bundle"),
        )
    })?;
    let child_rules = rules_for_format(child, format);
    let mut child_mappings = BTreeMap::new();
    let mut wire_names = BTreeMap::new();
    let mut paths = BTreeMap::new();
    for (member, spec) in &descriptor.mappings {
        if !child.attributes.iter().any(|a| &a.name == member) {
            return Err(failure(
                ErrorReason::DanglingReference,
                Some(id),
                Some(member),
                "/mappings",
                format!("keyed mapping {member} names no attribute of {target}"),
            ));
        }
        let path = parse_child_map_path(id, member, spec)?;
        let child_rule = child_rules
            .iter()
            .find(|r| &r.to == member)
            .ok_or_else(|| {
                failure(
                    ErrorReason::DanglingReference,
                    Some(id),
                    Some(member),
                    "/mappings",
                    format!("keyed mapping {member} has no {format} rule on {target}"),
                )
            })?;
        let child_wire = child_rule
            .key
            .first()
            .cloned()
            .unwrap_or_else(|| member.clone());
        wire_names.insert(member.clone(), child_wire);
        child_mappings.insert(member.clone(), path.clone());
        paths.insert(member.clone(), path);
    }
    let keys_only = child_mappings.len() == 1
        && matches!(child_mappings.values().next(), Some(ChildMapPath::Key));
    let mut absent_action = crate::plan::AbsentAction::Skip;
    let mut default = None;
    match &attribute.default {
        DefaultValue::Absent => {
            if attribute.initialize_empty {
                absent_action = crate::plan::AbsentAction::Set;
            }
        }
        DefaultValue::Present(value) => {
            let value = super::neutral_to_value(value);
            if !matches!(value, DocValue::Null) {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    Some(id),
                    Some(&attribute.name),
                    "/mappings",
                    "keyed mappings cannot carry a non-null default in the KV plan",
                ));
            }
            absent_action = crate::plan::AbsentAction::Set;
            default = Some(Box::new(value));
        }
    }
    Ok(KvRow::ChildMap {
        wire,
        attribute: attribute.name.clone(),
        child_mappings,
        wire_names,
        paths,
        keys_only,
        attr_type: target.clone(),
        plan: Some(target.clone()),
        collection: true,
        root: descriptor.root,
        absent_action,
        default,
        render_nil: if matches!(render_nil, RenderNil::Omit) {
            None
        } else {
            Some(render_nil)
        },
        render_empty,
        custom: rule.custom.clone(),
        value_map: None,
        when_attribute: boxed_when_attribute(rule.when_attribute()),
        unmatched: rule.unmatched,
    })
}

fn mapping_keyed_target(
    id: &str,
    model: &ModelDocument,
    bundle: &Bundle,
    rules: &[KeyRule],
    root: bool,
) -> ContractResult<usize> {
    if rules.iter().any(|rule| {
        rule.root_mappings
            .as_ref()
            .is_some_and(|descriptor| !descriptor.is_empty())
            || rule
                .child_mappings
                .as_ref()
                .is_some_and(|descriptor| !descriptor.is_empty())
    }) {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            None,
            "/mappings",
            "conflicting rule and mapping keyed descriptors",
        ));
    }
    let mut candidates = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        if rule.to.is_empty() {
            continue;
        }
        let Some(attribute) = model.attributes.iter().find(|a| a.name == rule.to) else {
            continue;
        };
        if matches!(attribute.collection, Collection::Bounded { .. })
            && matches!(
                &attribute.value_type,
                TypeRef::Model { id } if bundle.models.contains_key(id)
            )
        {
            candidates.push(index);
        }
    }
    if candidates.len() != 1 {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            None,
            "/mappings",
            if candidates.is_empty() {
                "keyed mapping needs one unambiguous model collection attribute"
            } else {
                "keyed mapping matches more than one model collection attribute"
            },
        ));
    }
    let index = candidates[0];
    if root && rules.len() != 1 {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            Some(rules[index].to.as_str()),
            "/mappings",
            "root mapping cannot be combined with other rules",
        ));
    }
    Ok(index)
}

/// Class-level discriminator declared by a model's own key-value mapping rule
/// (`polymorphic_map: { wire value => class path }`). Ruby resolves the
/// concrete class of every member of that type from the member document; a
/// missing or unknown key is an error for key-value formats, so there is no
/// fallthrough.
fn class_level_polymorphic_map(
    bundle: &Bundle,
    format: PlanFormat,
    child_id: &str,
) -> ContractResult<Option<PolymorphicMap>> {
    let Some(child) = bundle.models.get(child_id) else {
        return Ok(None);
    };
    let mapping = mapping_for_format(child, format);
    let Some(mapping) = mapping else {
        return Ok(None);
    };
    let mut found: Option<PolymorphicMap> = None;
    for rule in &mapping.rules {
        let Some(map) = rule.polymorphic_map.as_ref().filter(|map| !map.is_empty()) else {
            continue;
        };
        let key = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
        let mut cases = BTreeMap::new();
        for (wire, class_path) in map {
            let target = bundle
                .resolve_model_class(class_path, &child.register)
                .ok_or_else(|| {
                    failure(
                        ErrorReason::DanglingReference,
                        Some(child_id),
                        Some(&key),
                        "/mappings",
                        format!("polymorphic_map class {class_path} is not in the bundle"),
                    )
                })?;
            cases.insert(wire.clone(), target.clone());
        }
        let candidate = PolymorphicMap {
            discriminator: key,
            cases,
            fallthrough: None,
        };
        if found
            .as_ref()
            .is_some_and(|existing| existing != &candidate)
        {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                Some(child_id),
                None,
                "/mappings",
                "class-level polymorphic_map disagrees across rules",
            ));
        }
        found.get_or_insert(candidate);
    }
    Ok(found)
}

fn compile_model(
    id: &str,
    model: &ModelDocument,
    format: PlanFormat,
    bundle: &Bundle,
) -> ContractResult<Plan> {
    if format == PlanFormat::Xml {
        return compile_xml_model(id, model);
    }
    let mapping = mapping_for_format(model, format);
    let rules = rules_for_format(model, format);
    let mut mapping_keyed: Option<(usize, KeyedDescriptor)> = None;
    if let Some(mapping) = mapping {
        let root_descriptor = mapping
            .root_mappings
            .as_ref()
            .filter(|descriptor| !descriptor.is_empty());
        let child_descriptor = mapping
            .child_mappings
            .as_ref()
            .filter(|descriptor| !descriptor.is_empty());
        match (root_descriptor, child_descriptor) {
            (Some(_), Some(_)) => {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    Some(id),
                    None,
                    "/mappings",
                    "mapping carries both root and child keyed descriptors",
                ))
            }
            (Some(descriptor), None) => {
                let index = mapping_keyed_target(id, model, bundle, &rules, true)?;
                mapping_keyed = Some((
                    index,
                    KeyedDescriptor {
                        mappings: descriptor.clone(),
                        root: true,
                    },
                ));
            }
            (None, Some(descriptor)) => {
                let index = mapping_keyed_target(id, model, bundle, &rules, false)?;
                mapping_keyed = Some((
                    index,
                    KeyedDescriptor {
                        mappings: descriptor.clone(),
                        root: false,
                    },
                ));
            }
            (None, None) => {}
        }
    }
    let has_rule_root = rules.iter().any(|rule| {
        rule.root_mappings
            .as_ref()
            .is_some_and(|descriptor| !descriptor.is_empty())
    });
    if has_rule_root && rules.len() > 1 {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            Some(id),
            None,
            "/mappings",
            "root mapping cannot be combined with other mappings",
        ));
    }
    let mut rows = Vec::with_capacity(rules.len());
    let mut hook_only_rows = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        let wire = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
        if (rule.is_partition() || !rule.unmatched.is_drop()) && rule.custom.is_some() {
            return Err(when_attribute_refusal(
                id,
                &rule.to,
                "/mappings",
                "when_attribute cannot be combined with custom with:/delegate hooks in key-value mappings",
            ));
        }
        if rule.to.is_empty() {
            // Hook-only rule (`custom` without `to`): a placeholder row carrying
            // the hook names so the plan refusal gate reports it by name.
            hook_only_rows.push(rows.len());
            rows.push(KvRow::Scalar {
                wire: wire.clone(),
                // Name the key in the refusal record (per-key hook refusal).
                attribute: wire,
                scalar_type: ScalarType::Builtin(BuiltinType::String),
                collection: false,
                absent_action: crate::plan::AbsentAction::Skip,
                default: None,
                empty_collection_default: false,
                render_nil: RenderNil::Omit,
                render_empty: RenderNil::Omit,
                render_default: false,
                custom: rule.custom.clone(),
                value_map: None,
                when_attribute: Default::default(),
                unmatched: Default::default(),
            });
            continue;
        }
        let Some(attribute) = model.attributes.iter().find(|a| a.name == rule.to) else {
            return Err(failure(
                ErrorReason::DanglingReference,
                Some(id),
                Some(&rule.to),
                "/mappings",
                format!("rule key {wire} targets unknown attribute {}", rule.to),
            ));
        };
        let collection = !matches!(attribute.collection, Collection::Scalar(_));
        if let Collection::Bounded {
            class_binding: Some(_),
            ..
        } = &attribute.collection
        {
            return Err(failure(
                ErrorReason::MissingTypeBinding,
                Some(id),
                Some(&attribute.name),
                "/mappings",
                "custom collection binding unsupported",
            ));
        }
        let render_nil = render_nil_from_rule(rule)?;
        let render_empty = render_empty_from_rule(rule)?;
        check_kv_render(id, &attribute.name, format, render_nil, render_empty)?;
        let rule_root = rule
            .root_mappings
            .as_ref()
            .filter(|descriptor| !descriptor.is_empty());
        let rule_child = rule
            .child_mappings
            .as_ref()
            .filter(|descriptor| !descriptor.is_empty());
        if rule_root.is_some() && rule_child.is_some() {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                Some(id),
                Some(&attribute.name),
                "/mappings",
                "rule carries both root and child keyed descriptors",
            ));
        }
        let descriptor = if let Some(descriptor) = rule_root {
            Some(KeyedDescriptor {
                mappings: descriptor.clone(),
                root: true,
            })
        } else if let Some(descriptor) = rule_child {
            Some(KeyedDescriptor {
                mappings: descriptor.clone(),
                root: false,
            })
        } else if let Some((target_index, descriptor)) = &mapping_keyed {
            (*target_index == index).then(|| descriptor.clone())
        } else {
            None
        };
        if let Some(descriptor) = descriptor {
            if (rule.is_partition() || !rule.unmatched.is_drop())
                && matches!(attribute.value_type, TypeRef::Model { .. })
                && !matches!(attribute.collection, Collection::Scalar(_))
                && descriptor.root
                && rules.len() > 1
            {
                return Err(when_attribute_refusal(
                    id,
                    &attribute.name,
                    "/mappings",
                    "root mapping cannot be combined with other mappings",
                ));
            }
            rows.push(keyed_row(KeyedRowSpec {
                id,
                bundle,
                format,
                rule,
                attribute,
                descriptor: &descriptor,
                wire,
                render_nil,
                render_empty,
            })?);
            continue;
        }
        let mut absent_action = crate::plan::AbsentAction::Skip;
        let mut default = None;
        let mut empty_collection_default = false;
        match &attribute.default {
            DefaultValue::Absent => {
                if collection && attribute.initialize_empty {
                    absent_action = crate::plan::AbsentAction::Set;
                    empty_collection_default = true;
                }
            }
            DefaultValue::Present(value) => {
                let value = super::neutral_to_value(value);
                if matches!(attribute.value_type, TypeRef::Model { .. })
                    && !matches!(value, DocValue::Null)
                {
                    return Err(failure(
                        ErrorReason::UnsupportedMapping,
                        Some(id),
                        Some(&attribute.name),
                        "/mappings",
                        "model attributes cannot carry a non-null default in the KV plan",
                    ));
                }
                absent_action = crate::plan::AbsentAction::Set;
                default = Some(Box::new(value));
            }
        }
        let scalar_members = {
            let members = attribute.scalar_members();
            if members.is_empty() {
                None
            } else if !matches!(attribute.value_type, TypeRef::Model { .. }) {
                return Err(failure(
                    ErrorReason::UnsupportedType,
                    Some(id),
                    Some(&attribute.name),
                    "/mappings",
                    "polymorphic scalar members require a model attribute",
                ));
            } else {
                Some(Box::new(
                    members
                        .iter()
                        .map(|member| match member {
                            TypeRef::Builtin { name } => Ok(ScalarType::Builtin(name.clone())),
                            TypeRef::Value { id: type_id } => {
                                Ok(ScalarType::Custom(type_id.clone()))
                            }
                            TypeRef::Model { .. } | TypeRef::Union { .. } => Err(failure(
                                ErrorReason::UnsupportedType,
                                Some(id),
                                Some(&attribute.name),
                                "/mappings",
                                "polymorphic scalar members must be builtin or value types",
                            )),
                        })
                        .collect::<ContractResult<Vec<_>>>()?,
                ))
            }
        };
        match &attribute.value_type {
            TypeRef::Model { id: target } => {
                let discriminator = rule
                    .discriminator
                    .clone()
                    .or_else(|| attribute.discriminator.clone());
                let polymorphic_map = match discriminator {
                    Some(discriminator) => Some(PolymorphicMap {
                        discriminator: discriminator.attribute,
                        cases: discriminator.cases,
                        // Ruby's `resolve_polymorphic_class` keeps the declared
                        // type when the discriminator is missing or unknown.
                        fallthrough: Some(target.clone()),
                    }),
                    None => class_level_polymorphic_map(bundle, format, target)?,
                };
                rows.push(KvRow::Model {
                    wire,
                    attribute: attribute.name.clone(),
                    plan: target.clone(),
                    child_register: target
                        .rsplit_once('@')
                        .map(|(_, register)| register.to_owned()),
                    polymorphic_map,
                    scalar_members,
                    collection,
                    absent_action,
                    default,
                    empty_collection_default,
                    render_nil,
                    render_empty,
                    render_default: false,
                    custom: rule.custom.clone(),
                    value_map: None,
                    when_attribute: boxed_when_attribute(rule.when_attribute()),
                    unmatched: rule.unmatched,
                });
            }
            TypeRef::Builtin { name } => {
                rows.push(KvRow::Scalar {
                    wire,
                    attribute: attribute.name.clone(),
                    scalar_type: ScalarType::Builtin(name.clone()),
                    collection,
                    absent_action,
                    default,
                    empty_collection_default,
                    render_nil,
                    render_empty,
                    render_default: false,
                    custom: rule.custom.clone(),
                    value_map: None,
                    when_attribute: boxed_when_attribute(rule.when_attribute()),
                    unmatched: rule.unmatched,
                });
            }
            TypeRef::Value { id: type_id } => {
                rows.push(KvRow::Scalar {
                    wire,
                    attribute: attribute.name.clone(),
                    scalar_type: ScalarType::Custom(type_id.clone()),
                    collection,
                    absent_action,
                    default,
                    empty_collection_default,
                    render_nil,
                    render_empty,
                    render_default: false,
                    custom: rule.custom.clone(),
                    value_map: None,
                    when_attribute: boxed_when_attribute(rule.when_attribute()),
                    unmatched: rule.unmatched,
                });
            }
            TypeRef::Union { .. } => {
                return Err(failure(
                    ErrorReason::UnsupportedType,
                    Some(id),
                    Some(&attribute.name),
                    "/mappings",
                    "union attributes have no compiled KV plan row",
                ))
            }
        }
    }
    // A keyed/child-mapping partition and an item partition cannot share one
    // wire key: their occurrences and emitted values have different shapes.
    for row in &rows {
        if !row.is_partition() {
            continue;
        }
        let Some(wire) = row.wire() else { continue };
        let keyed = rows
            .iter()
            .any(|other| other.wire() == Some(wire) && matches!(other, KvRow::ChildMap { .. }));
        let item = rows.iter().any(|other| {
            other.wire() == Some(wire)
                && matches!(other, KvRow::Scalar { .. } | KvRow::Model { .. })
        });
        if keyed && item {
            return Err(when_attribute_refusal(
                id,
                "",
                "/mappings",
                format!(
                    "when_attribute cannot mix keyed/child-mapping rules with item rules on wire key {wire}"
                ),
            ));
        }
    }
    Ok(Plan::kv(
        format,
        model.model.clone(),
        Some(model.register.clone()),
        rows,
        None,
    )
    .with_hook_only_rows(hook_only_rows))
}

/// Compile one KV format over the whole bundle. Model IDs double as plan IDs.
pub fn compile_plan_graph(bundle: &Bundle, format: PlanFormat) -> ContractResult<PlanGraph> {
    let mut graph = PlanGraph::new();
    for (id, model) in &bundle.models {
        let plan = compile_model(id, model, format, bundle)?;
        graph.insert(id.clone(), plan);
    }
    graph.validate().map_err(plan_error)?;
    Ok(graph)
}

/// The executable runtime surface over one portable declaration: hydrate and
/// emit documents on the existing KV plan executor, and verify the declaration
/// identity.
pub struct PortableRuntime {
    declaration: PortableDeclaration,
    materialized: MaterializedDeclaration,
    type_bindings: TypeBindings,
    custom_casts: BTreeMap<String, CustomCastFn>,
    host_bridge: Option<Arc<dyn HostBridge>>,
    json_graph: PlanGraph,
    yaml_graph: PlanGraph,
    toml_graph: PlanGraph,
    xml_graph: PlanGraph,
    hash_graph: PlanGraph,
}

impl PortableRuntime {
    pub fn new(
        declaration: PortableDeclaration,
        options: MaterializeOptions,
    ) -> ContractResult<Self> {
        let materialized = declaration.materialize_with(&options)?;
        let json_graph = compile_plan_graph(declaration.bundle(), PlanFormat::Json)?;
        let yaml_graph = compile_plan_graph(declaration.bundle(), PlanFormat::Yaml)?;
        let toml_graph = compile_plan_graph(declaration.bundle(), PlanFormat::Toml)?;
        let xml_graph = compile_plan_graph(declaration.bundle(), PlanFormat::Xml)?;
        let hash_graph = compile_plan_graph(declaration.bundle(), PlanFormat::Hash)?;
        Ok(Self {
            declaration,
            materialized,
            type_bindings: options.type_bindings,
            custom_casts: BTreeMap::new(),
            host_bridge: None,
            json_graph,
            yaml_graph,
            toml_graph,
            xml_graph,
            hash_graph,
        })
    }

    /// Register a native caster for a trusted custom value type binding.
    pub fn with_custom_cast(mut self, type_id: impl Into<String>, caster: CustomCastFn) -> Self {
        self.custom_casts.insert(type_id.into(), caster);
        self
    }

    /// Install a host callback bridge for executable hook slots, value
    /// transforms and executable defaults (lutaml-rs#228).
    pub fn with_host_bridge(mut self, bridge: Arc<dyn HostBridge>) -> Self {
        self.host_bridge = Some(bridge);
        self
    }

    pub fn host_bridge(&self) -> Option<&dyn HostBridge> {
        self.host_bridge.as_deref()
    }

    pub fn declaration(&self) -> &PortableDeclaration {
        &self.declaration
    }

    pub fn materialized(&self) -> &MaterializedDeclaration {
        &self.materialized
    }

    pub fn hooks(&self, model_id: &str) -> Option<SerializationHooks> {
        self.materialized.hooks(model_id)
    }

    pub fn verify_materialization(&self) -> ContractResult<VerifiedMaterialization> {
        self.declaration
            .verify_materialization(&MaterializeOptions {
                type_bindings: self.type_bindings.clone(),
            })
    }

    pub fn graph(&self, format: PlanFormat) -> Option<&PlanGraph> {
        match format {
            PlanFormat::Json | PlanFormat::Jsonl => Some(&self.json_graph),
            PlanFormat::Yaml | PlanFormat::Yamls => Some(&self.yaml_graph),
            PlanFormat::Toml => Some(&self.toml_graph),
            PlanFormat::Xml => Some(&self.xml_graph),
            PlanFormat::Hash => Some(&self.hash_graph),
        }
    }

    /// Compile a stream plan graph (`jsonl`, `yamls`) over the declaration.
    /// Stream plans carry the stream format on every plan row.
    pub fn stream_graph(&self, format: PlanFormat) -> ContractResult<PlanGraph> {
        compile_plan_graph(self.declaration.bundle(), format)
    }

    pub(crate) fn executor(&self) -> Executor {
        let mut executor = Executor::new()
            .with_type_bindings(self.type_bindings.clone())
            .with_portable_decimal_lexical(true);
        for (type_id, caster) in &self.custom_casts {
            executor = executor.with_custom_cast(type_id.clone(), *caster);
        }
        if let Some(bridge) = &self.host_bridge {
            executor = executor.with_host_bridge(Arc::clone(bridge));
        }
        executor
    }

    pub fn hydrate(
        &self,
        format: PlanFormat,
        model_id: &str,
        input: &DocValue,
    ) -> ContractResult<HydratedDocument> {
        let graph = self.graph(format).ok_or_else(|| {
            failure(
                ErrorReason::UnsupportedFormat,
                Some(model_id),
                None,
                "/plan",
                crate::capability::clause_detail(
                    &crate::capability::FORMAT_UNSUPPORTED,
                    format!("format {format} is not executable here"),
                ),
            )
        })?;
        self.executor()
            .hydrate(graph, model_id, input)
            .map_err(|error| {
                let mut failure = execution_error(error);
                if failure.format.is_none() {
                    failure.format = Some(format.as_str().to_owned());
                }
                failure
            })
    }

    pub fn hydrate_json(&self, model_id: &str, input: &str) -> ContractResult<HydratedDocument> {
        let value = DocValue::parse_json(input).map_err(|error| {
            failure(
                ErrorReason::InvalidDocument,
                Some(model_id),
                None,
                "/input",
                error.to_string(),
            )
        })?;
        self.hydrate(PlanFormat::Json, model_id, &value)
    }

    pub fn emit(
        &self,
        format: PlanFormat,
        model_id: &str,
        document: &HydratedDocument,
    ) -> ContractResult<DocValue> {
        let graph = self.graph(format).ok_or_else(|| {
            failure(
                ErrorReason::UnsupportedFormat,
                Some(model_id),
                None,
                "/plan",
                crate::capability::clause_detail(
                    &crate::capability::FORMAT_UNSUPPORTED,
                    format!("format {format} is not executable here"),
                ),
            )
        })?;
        self.executor()
            .emit(graph, model_id, document)
            .map_err(|error| {
                let mut failure = execution_error(error);
                if failure.format.is_none() {
                    failure.format = Some(format.as_str().to_owned());
                }
                failure
            })
    }

    pub fn emit_json(&self, document: &HydratedDocument) -> ContractResult<String> {
        let model_id = document.root_node().plan_id.clone();
        Ok(self
            .emit(PlanFormat::Json, &model_id, document)?
            .to_json_string())
    }

    pub fn round_trip_json(&self, model_id: &str, input: &str) -> ContractResult<String> {
        let document = self.hydrate_json(model_id, input)?;
        self.emit_json(&document)
    }

    /// Evolve a source wire document from `from_model_id` into
    /// `target_model_id` through the declared `evolution` chain and hydrate
    /// the evolved document under the target model.
    pub fn evolve(
        &self,
        target_model_id: &str,
        from_model_id: &str,
        input: &DocValue,
    ) -> ContractResult<HydratedDocument> {
        let evolved = evolution::evolve_value(
            self.declaration.bundle(),
            target_model_id,
            from_model_id,
            input,
        )?;
        self.hydrate(PlanFormat::Json, target_model_id, &evolved)
    }

    /// Evolve a JSON wire document with host callbacks for the executable
    /// evolution bodies (`detect_version`, `wire_merge with:`) and emit the
    /// target model as JSON. Passing `from_model_id` as `None` asks the
    /// bound `detect_version` callback for the source model.
    pub fn evolve_json_with_bindings(
        &self,
        target_model_id: &str,
        from_model_id: Option<&str>,
        input: &str,
        bindings: &crate::portable::host::EvolutionBindings,
    ) -> ContractResult<String> {
        let value = DocValue::parse_json(input).map_err(|error| {
            failure(
                ErrorReason::InvalidDocument,
                Some(target_model_id),
                None,
                "/input",
                error.to_string(),
            )
        })?;
        let evolved = evolution::evolve_value_with_bindings(
            self.declaration.bundle(),
            target_model_id,
            from_model_id,
            &value,
            bindings,
        )?;
        let document = self.hydrate(PlanFormat::Json, target_model_id, &evolved)?;
        self.emit_json(&document)
    }

    /// Evolve a JSON wire document and emit the target model as JSON.
    pub fn evolve_json(
        &self,
        target_model_id: &str,
        from_model_id: &str,
        input: &str,
    ) -> ContractResult<String> {
        let value = DocValue::parse_json(input).map_err(|error| {
            failure(
                ErrorReason::InvalidDocument,
                Some(target_model_id),
                None,
                "/input",
                error.to_string(),
            )
        })?;
        let document = self.evolve(target_model_id, from_model_id, &value)?;
        self.emit_json(&document)
    }

    /// Incremental projection of a hydrated document against a previous
    /// emitted neutral document (`Executor::delta_put`). The result equals
    /// full emission while reusing unchanged subtrees; unsupported plan
    /// shapes refuse with a named `edit.delta_*` clause.
    pub fn delta_put(
        &self,
        format: PlanFormat,
        model_id: &str,
        previous: &DocValue,
        document: &HydratedDocument,
    ) -> ContractResult<DocValue> {
        let graph = self.graph(format).ok_or_else(|| {
            failure(
                ErrorReason::UnsupportedFormat,
                Some(model_id),
                None,
                "/plan",
                crate::capability::clause_detail(
                    &crate::capability::FORMAT_UNSUPPORTED,
                    format!("format {format} is not executable here"),
                ),
            )
        })?;
        self.executor()
            .delta_put(graph, model_id, previous, document)
            .map_err(|error| {
                let clause = error.clause.clone();
                let mut failure = failure(
                    ErrorReason::UnsupportedMapping,
                    Some(model_id),
                    None,
                    "/delta",
                    error.to_string(),
                );
                failure.rule = Some(clause);
                failure
            })
    }

    /// JSON-wire delta put for host bindings: `previous_json` is the previous
    /// neutral emission and `document_json` is a hydrated document produced by
    /// `portable_hydrate_json` (`RuntimeDocument` wire). Returns the delta JSON
    /// bytes.
    pub fn delta_put_json(
        &self,
        model_id: &str,
        previous_json: &str,
        document_json: &str,
    ) -> ContractResult<String> {
        let previous = DocValue::parse_json(previous_json).map_err(|error| {
            failure(
                ErrorReason::InvalidDocument,
                Some(model_id),
                None,
                "/previous",
                error.to_string(),
            )
        })?;
        let document = RuntimeDocument::from_json(document_json)?;
        Ok(self
            .delta_put(PlanFormat::Json, model_id, &previous, &document)?
            .to_json_string())
    }
}

// ---------------------------------------------------------------------------
// Serialization of hydrated documents across a JSON boundary (wasm/Node)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct DocumentWire {
    root: usize,
    nodes: Vec<ModelWire>,
}

#[derive(Serialize, Deserialize)]
struct ModelWire {
    plan_id: String,
    model: String,
    fields: Vec<(String, FieldWire)>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FieldWire {
    Absent,
    Null,
    Value { value: ValueWire },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ValueWire {
    Null,
    Boolean { value: bool },
    Text { builtin: BuiltinType, value: String },
    Array { items: Vec<ValueWire> },
    Model { node: usize },
    Raw { value: DocValue },
}

/// Encode a hydrated document tree as JSON with exact lexical values preserved.
pub struct RuntimeDocument;

impl RuntimeDocument {
    pub fn to_value(document: &HydratedDocument) -> serde_json::Value {
        let nodes = document
            .nodes
            .iter()
            .map(|node| ModelWire {
                plan_id: node.plan_id.clone(),
                model: node.model.clone(),
                fields: node
                    .fields
                    .iter()
                    .map(|(name, field)| {
                        let wire = match field {
                            FieldValue::Absent => FieldWire::Absent,
                            FieldValue::Null => FieldWire::Null,
                            FieldValue::Value(value) => FieldWire::Value {
                                value: Self::value_to_wire(value),
                            },
                        };
                        (name.clone(), wire)
                    })
                    .collect(),
            })
            .collect();
        serde_json::to_value(DocumentWire {
            root: document.root,
            nodes,
        })
        .expect("hydrated document wire serializes")
    }

    pub fn to_json(document: &HydratedDocument) -> ContractResult<String> {
        serde_json::to_string(&Self::to_value(document))
            .map_err(|e| failure(ErrorReason::InvalidDocument, None, None, "", e.to_string()))
    }

    pub fn from_value(value: &serde_json::Value) -> ContractResult<HydratedDocument> {
        let wire: DocumentWire = serde_json::from_value(value.clone()).map_err(|e| {
            failure(
                ErrorReason::InvalidDocument,
                None,
                None,
                "/document",
                e.to_string(),
            )
        })?;
        if wire.nodes.is_empty() || wire.root >= wire.nodes.len() {
            return Err(failure(
                ErrorReason::InvalidDocument,
                None,
                None,
                "/document/root",
                "hydrated document root is out of range",
            ));
        }
        let node_count = wire.nodes.len();
        let mut nodes = Vec::with_capacity(node_count);
        for node in wire.nodes {
            let mut fields = Vec::with_capacity(node.fields.len());
            for (name, field) in node.fields {
                let field = match field {
                    FieldWire::Absent => FieldValue::Absent,
                    FieldWire::Null => FieldValue::Null,
                    FieldWire::Value { value } => {
                        FieldValue::Value(Self::value_from_wire(value, node_count)?)
                    }
                };
                fields.push((name, field));
            }
            nodes.push(HydratedModel {
                plan_id: node.plan_id,
                model: node.model,
                fields,
                present_attributes: Default::default(),
                content_order: Vec::new(),
            });
        }
        Ok(HydratedDocument {
            root: wire.root,
            nodes,
            namespace_prefixes: Default::default(),
        })
    }

    pub fn from_json(input: &str) -> ContractResult<HydratedDocument> {
        let value: serde_json::Value = serde_json::from_str(input).map_err(|e| {
            failure(
                ErrorReason::InvalidDocument,
                None,
                None,
                "/document",
                e.to_string(),
            )
        })?;
        Self::from_value(&value)
    }

    fn value_to_wire(value: &HydratedValue) -> ValueWire {
        match value {
            HydratedValue::Null => ValueWire::Null,
            HydratedValue::Scalar(ScalarValue::Boolean(flag)) => {
                ValueWire::Boolean { value: *flag }
            }
            HydratedValue::Scalar(ScalarValue::Text { builtin, value }) => ValueWire::Text {
                builtin: builtin.clone(),
                value: value.clone(),
            },
            HydratedValue::Array(items) => ValueWire::Array {
                items: items.iter().map(Self::value_to_wire).collect(),
            },
            HydratedValue::Model(node) => ValueWire::Model { node: *node },
            HydratedValue::Raw(value) => ValueWire::Raw {
                value: value.clone(),
            },
        }
    }

    fn value_from_wire(value: ValueWire, node_count: usize) -> ContractResult<HydratedValue> {
        Ok(match value {
            ValueWire::Null => HydratedValue::Null,
            ValueWire::Boolean { value } => HydratedValue::Scalar(ScalarValue::Boolean(value)),
            ValueWire::Text { builtin, value } => {
                HydratedValue::Scalar(ScalarValue::Text { builtin, value })
            }
            ValueWire::Array { items } => HydratedValue::Array(
                items
                    .into_iter()
                    .map(|item| Self::value_from_wire(item, node_count))
                    .collect::<ContractResult<Vec<_>>>()?,
            ),
            ValueWire::Model { node } => {
                if node >= node_count {
                    return Err(failure(
                        ErrorReason::InvalidDocument,
                        None,
                        None,
                        "/document",
                        "model node reference is out of range",
                    ));
                }
                HydratedValue::Model(node)
            }
            ValueWire::Raw { value } => HydratedValue::Raw(value),
        })
    }
}
