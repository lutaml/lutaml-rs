//! Direct plan graph construction helpers.
//!
//! Host bindings and generated codecs can build a [`PlanGraph`] from typed
//! rows without ever producing or parsing wire text: [`PlanGraphBuilder`]
//! collects plans, [`PlanBuilder`] appends rows with their serde defaults, and
//! [`KvRow`] associated constructors plus `with_*` setters cover the common
//! row options. [`PlanGraphBuilder::build`] validates the finished graph with
//! the same rules as [`PlanGraph::validate`].
//!
//! The resulting graph is identical to one loaded from the JSON wire: both
//! representations are the same typed structures, and the wire encoders in
//! [`super::wire`] serialize them deterministically.

use super::{
    AbsentAction, ChildMapPath, CustomSerialization, KvRow, Plan, PlanError, PlanFormat, PlanGraph,
    PlanId, PolymorphicMap, RenderNil, ScalarType, UnmappedRow, XmlRootNamespace, XmlRow,
    XmlRowKind, PLAN_VERSION,
};
use crate::contracts::UnmatchedPolicy;
use crate::value::Value;
use std::collections::{BTreeMap, BTreeSet};

impl KvRow {
    /// A scalar key-value row with serde defaults: not a collection, absent
    /// `Set`, no default, `render_nil: omit`, `render_empty: omit`, no hooks.
    pub fn scalar(
        wire: impl Into<String>,
        attribute: impl Into<String>,
        scalar_type: impl Into<ScalarType>,
    ) -> Self {
        Self::Scalar {
            wire: wire.into(),
            attribute: attribute.into(),
            scalar_type: scalar_type.into(),
            collection: false,
            absent_action: AbsentAction::Set,
            default: None,
            empty_collection_default: false,
            render_nil: RenderNil::Omit,
            render_empty: RenderNil::Omit,
            render_default: false,
            custom: None,
            value_map: None,
            when_attribute: None,
            unmatched: UnmatchedPolicy::Drop,
        }
    }

    /// A nested model row referencing `plan`, with serde defaults: not a
    /// collection, absent `Set`, no polymorphic map.
    pub fn model(
        wire: impl Into<String>,
        attribute: impl Into<String>,
        plan: impl Into<PlanId>,
    ) -> Self {
        Self::Model {
            wire: wire.into(),
            attribute: attribute.into(),
            plan: plan.into(),
            child_register: None,
            polymorphic_map: None,
            scalar_members: None,
            collection: false,
            absent_action: AbsentAction::Set,
            default: None,
            empty_collection_default: false,
            render_nil: RenderNil::Omit,
            render_empty: RenderNil::Omit,
            render_default: false,
            custom: None,
            value_map: None,
            when_attribute: None,
            unmatched: UnmatchedPolicy::Drop,
        }
    }

    /// A child-map row with serde defaults: a collection (`collection: true`),
    /// absent `Skip`, no nested plan yet.
    pub fn child_map(wire: impl Into<String>, attribute: impl Into<String>) -> Self {
        Self::ChildMap {
            wire: wire.into(),
            attribute: attribute.into(),
            child_mappings: BTreeMap::new(),
            wire_names: BTreeMap::new(),
            paths: BTreeMap::new(),
            keys_only: false,
            attr_type: String::new(),
            plan: None,
            collection: true,
            root: false,
            absent_action: AbsentAction::Skip,
            default: None,
            render_nil: None,
            render_empty: RenderNil::Omit,
            custom: None,
            value_map: None,
            when_attribute: None,
            unmatched: UnmatchedPolicy::Drop,
        }
    }

    /// The catch-all unmapped row (`map_unmapped`).
    pub fn unmapped(
        target: impl Into<String>,
        claimed: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self::Unmapped {
            target: target.into(),
            claimed: claimed.into_iter().map(Into::into).collect(),
        }
    }

    /// Set the row's collection flag (scalar, model and child-map rows).
    pub fn with_collection(mut self, collection: bool) -> Self {
        match &mut self {
            Self::Scalar {
                collection: flag, ..
            }
            | Self::Model {
                collection: flag, ..
            }
            | Self::ChildMap {
                collection: flag, ..
            } => *flag = collection,
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Set the absent-key action (scalar, model and child-map rows).
    pub fn with_absent_action(mut self, action: AbsentAction) -> Self {
        match &mut self {
            Self::Scalar { absent_action, .. }
            | Self::Model { absent_action, .. }
            | Self::ChildMap { absent_action, .. } => *absent_action = action,
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Set the static default value (scalar, model and child-map rows).
    pub fn with_default(mut self, default: Value) -> Self {
        match &mut self {
            Self::Scalar { default: slot, .. }
            | Self::Model { default: slot, .. }
            | Self::ChildMap { default: slot, .. } => *slot = Some(Box::new(default)),
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Set the nil rendering policy (scalar and model rows; child-map rows
    /// store the policy as `Some`).
    pub fn with_render_nil(mut self, policy: RenderNil) -> Self {
        match &mut self {
            Self::Scalar { render_nil, .. } | Self::Model { render_nil, .. } => {
                *render_nil = policy
            }
            Self::ChildMap { render_nil, .. } => *render_nil = Some(policy),
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Set the empty rendering policy (scalar, model and child-map rows).
    pub fn with_render_empty(mut self, policy: RenderNil) -> Self {
        match &mut self {
            Self::Scalar { render_empty, .. }
            | Self::Model { render_empty, .. }
            | Self::ChildMap { render_empty, .. } => *render_empty = policy,
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Whether a default-valued attribute stays on the wire (scalar and model
    /// rows).
    pub fn with_render_default(mut self, render: bool) -> Self {
        match &mut self {
            Self::Scalar { render_default, .. } | Self::Model { render_default, .. } => {
                *render_default = render
            }
            Self::ChildMap { .. } | Self::Unmapped { .. } => {}
        }
        self
    }

    /// Attach the custom serialization hook slots (scalar, model and
    /// child-map rows).
    pub fn with_custom(mut self, custom: CustomSerialization) -> Self {
        match &mut self {
            Self::Scalar { custom: slot, .. }
            | Self::Model { custom: slot, .. }
            | Self::ChildMap { custom: slot, .. } => *slot = Some(custom),
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Attach a static `value_map` (scalar, model and child-map rows).
    pub fn with_value_map(mut self, value_map: BTreeMap<String, Value>) -> Self {
        match &mut self {
            Self::Scalar {
                value_map: slot, ..
            }
            | Self::Model {
                value_map: slot, ..
            }
            | Self::ChildMap {
                value_map: slot, ..
            } => *slot = Some(Box::new(value_map)),
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Attach a class-level discriminator map (model rows only).
    pub fn with_polymorphic_map(mut self, map: PolymorphicMap) -> Self {
        if let Self::Model {
            polymorphic_map, ..
        } = &mut self
        {
            *polymorphic_map = Some(map);
        }
        self
    }

    /// Attach scalar member types admitted by an attribute-level polymorphic
    /// list alongside the model cases (model rows only). An empty list leaves
    /// the row model-only.
    pub fn with_scalar_members(
        mut self,
        members: impl IntoIterator<Item = impl Into<ScalarType>>,
    ) -> Self {
        let members: Vec<ScalarType> = members.into_iter().map(Into::into).collect();
        if let Self::Model { scalar_members, .. } = &mut self {
            *scalar_members = (!members.is_empty()).then(|| Box::new(members));
        }
        self
    }

    /// Attach `when_attribute` discriminator pairs (scalar, model and
    /// child-map rows). An empty map leaves the row unpartitioned.
    pub fn with_when_attribute(mut self, pairs: BTreeMap<String, String>) -> Self {
        let pairs = (!pairs.is_empty()).then(|| Box::new(pairs));
        match &mut self {
            Self::Scalar { when_attribute, .. }
            | Self::Model { when_attribute, .. }
            | Self::ChildMap { when_attribute, .. } => *when_attribute = pairs,
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Attach the unclaimed-occurrence policy (`when_attribute` rows).
    pub fn with_unmatched_policy(mut self, policy: UnmatchedPolicy) -> Self {
        match &mut self {
            Self::Scalar { unmatched, .. }
            | Self::Model { unmatched, .. }
            | Self::ChildMap { unmatched, .. } => *unmatched = policy,
            Self::Unmapped { .. } => {}
        }
        self
    }

    /// Set the child-map's nested plan id and child attribute type.
    pub fn with_child_plan(
        mut self,
        plan: impl Into<PlanId>,
        attr_type: impl Into<String>,
    ) -> Self {
        if let Self::ChildMap {
            plan: slot,
            attr_type: type_slot,
            ..
        } = &mut self
        {
            *slot = Some(plan.into());
            *type_slot = attr_type.into();
        }
        self
    }

    /// Set the child-map's child mappings table.
    pub fn with_child_mappings(mut self, mappings: BTreeMap<String, ChildMapPath>) -> Self {
        if let Self::ChildMap { child_mappings, .. } = &mut self {
            *child_mappings = mappings;
        }
        self
    }
}

impl XmlRow {
    /// An XML row of `kind` with all other fields at their defaults.
    pub fn of_kind(kind: XmlRowKind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }
}

/// Builder for one [`Plan`] with typed rows.
///
/// `scalar`, `model` and `child_map` append key-value rows; `xml_row`
/// appends XML rows. [`PlanBuilder::build`] refuses a plan whose rows belong
/// to the other lane, matching [`PlanGraph::validate`].
#[derive(Clone, Debug)]
pub struct PlanBuilder {
    id: PlanId,
    format: PlanFormat,
    model: String,
    register: Option<String>,
    kv_rows: Vec<KvRow>,
    xml_rows: Vec<XmlRow>,
    unmapped: Option<UnmappedRow>,
    root: Option<String>,
    namespace: Option<XmlRootNamespace>,
    mixed_content: Option<bool>,
    element_order: Option<Vec<String>>,
    ordered: Option<bool>,
    hook_only_rows: Vec<usize>,
}

impl PlanBuilder {
    pub fn new(
        id: impl Into<PlanId>,
        format: PlanFormat,
        model: impl Into<String>,
        register: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            format,
            model: model.into(),
            register,
            kv_rows: Vec::new(),
            xml_rows: Vec::new(),
            unmapped: None,
            root: None,
            namespace: None,
            mixed_content: None,
            element_order: None,
            ordered: None,
            hook_only_rows: Vec::new(),
        }
    }

    /// Append a scalar row with serde defaults.
    pub fn scalar(
        mut self,
        wire: impl Into<String>,
        attribute: impl Into<String>,
        scalar_type: impl Into<ScalarType>,
    ) -> Self {
        self.kv_rows
            .push(KvRow::scalar(wire, attribute, scalar_type));
        self
    }

    /// Append a nested-model row with serde defaults.
    pub fn model(
        mut self,
        wire: impl Into<String>,
        attribute: impl Into<String>,
        plan: impl Into<PlanId>,
    ) -> Self {
        self.kv_rows.push(KvRow::model(wire, attribute, plan));
        self
    }

    /// Append a child-map row with serde defaults.
    pub fn child_map(mut self, wire: impl Into<String>, attribute: impl Into<String>) -> Self {
        self.kv_rows.push(KvRow::child_map(wire, attribute));
        self
    }

    /// Append a fully built key-value row.
    pub fn row(mut self, row: KvRow) -> Self {
        self.kv_rows.push(row);
        self
    }

    /// Append a fully built XML row.
    pub fn xml_row(mut self, row: XmlRow) -> Self {
        self.xml_rows.push(row);
        self
    }

    /// Attach the envelope `unmapped` row.
    pub fn unmapped(
        mut self,
        target: impl Into<String>,
        claimed: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.unmapped = Some(UnmappedRow {
            target: target.into(),
            claimed: claimed.into_iter().map(Into::into).collect::<BTreeSet<_>>(),
        });
        self
    }

    /// Mark key-value row indices whose rule is hook-only.
    pub fn hook_only_rows(mut self, rows: impl IntoIterator<Item = usize>) -> Self {
        self.hook_only_rows.extend(rows);
        self
    }

    /// Attach the explicit XML root element name.
    pub fn with_root(mut self, root: impl Into<String>) -> Self {
        self.root = Some(root.into());
        self
    }

    /// Attach the XML root element namespace.
    pub fn with_namespace(mut self, uri: impl Into<String>, prefix: Option<String>) -> Self {
        self.namespace = Some(XmlRootNamespace {
            uri: uri.into(),
            prefix,
        });
        self
    }

    /// Mark the plan as mixed-content.
    pub fn with_mixed_content(mut self, mixed: bool) -> Self {
        self.mixed_content = Some(mixed);
        self
    }

    /// Set the XML ordered flag.
    pub fn ordered(mut self, ordered: bool) -> Self {
        self.ordered = Some(ordered);
        self
    }

    /// Set the XML ordered-content element order metadata.
    pub fn element_order(mut self, order: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.element_order = Some(order.into_iter().map(Into::into).collect());
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Build the plan, refusing rows that do not belong to the plan's format
    /// lane.
    pub fn build(self) -> Result<Plan, PlanError> {
        let mut plan = if self.format == PlanFormat::Xml {
            if !self.kv_rows.is_empty() {
                return Err(PlanError::InvalidWire {
                    plan_id: Some(self.id),
                    detail: "xml plan builder received key-value rows".into(),
                });
            }
            let mut plan = Plan::xml(self.model, self.register, self.xml_rows, self.element_order);
            plan.root = self.root;
            plan.namespace = self.namespace;
            plan.mixed_content = self.mixed_content;
            plan.ordered = self.ordered;
            plan
        } else {
            if !self.xml_rows.is_empty() {
                return Err(PlanError::InvalidWire {
                    plan_id: Some(self.id),
                    detail: "key-value plan builder received xml rows".into(),
                });
            }
            let mut plan = Plan::kv(
                self.format,
                self.model,
                self.register,
                self.kv_rows,
                self.unmapped,
            );
            plan.root = self.root;
            plan.namespace = self.namespace;
            plan.mixed_content = self.mixed_content;
            plan.element_order = self.element_order;
            plan.ordered = self.ordered;
            plan
        };
        plan.hook_only_rows = self.hook_only_rows;
        plan.plan_version = PLAN_VERSION;
        Ok(plan)
    }
}

/// Builder for a validated [`PlanGraph`] assembled from typed plans.
#[derive(Clone, Debug, Default)]
pub struct PlanGraphBuilder {
    plans: BTreeMap<PlanId, Plan>,
}

impl PlanGraphBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a plan under `id`, replacing any previous plan with that id.
    pub fn insert(&mut self, id: impl Into<PlanId>, plan: Plan) -> &mut Self {
        self.plans.insert(id.into(), plan);
        self
    }

    /// Alias for [`PlanGraphBuilder::insert`].
    pub fn add_plan(&mut self, id: impl Into<PlanId>, plan: Plan) -> &mut Self {
        self.insert(id, plan)
    }

    /// Build and insert a [`PlanBuilder`] under its own id.
    pub fn add(&mut self, builder: PlanBuilder) -> Result<&mut Self, PlanError> {
        let id = builder.id().to_owned();
        let plan = builder.build()?;
        self.plans.insert(id, plan);
        Ok(self)
    }

    pub fn plans(&self) -> &BTreeMap<PlanId, Plan> {
        &self.plans
    }

    pub fn len(&self) -> usize {
        self.plans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }

    /// Publish the staged plans as a validated graph. Nothing is returned if
    /// validation fails.
    pub fn build(self) -> Result<PlanGraph, PlanError> {
        let graph = PlanGraph {
            plan_version: PLAN_VERSION,
            plans: self.plans,
        };
        graph.validate()?;
        Ok(graph)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::BuiltinType;

    #[test]
    fn builder_matches_wire_loaded_graph() {
        let json_row = r#"{"kind":"scalar","wire":"name","attribute":"name","type":"string","absent_action":"set"}"#;
        let wire = format!(
            r#"{{"plan_version":1,"plans":{{"Node@default":{{"plan_version":1,"format":"json","model":"Node","register":"default","rows":[{json_row}],"unmapped":null}}}}}}"#
        );
        let expected = PlanGraph::from_json(&wire).unwrap();
        let mut builder = PlanGraphBuilder::new();
        builder
            .add(
                PlanBuilder::new(
                    "Node@default",
                    PlanFormat::Json,
                    "Node",
                    Some("default".into()),
                )
                .scalar("name", "name", BuiltinType::String),
            )
            .unwrap();
        let built = builder.build().unwrap();
        assert_eq!(built, expected);
    }

    #[test]
    fn builder_refuses_wrong_lane_rows() {
        let plan = PlanBuilder::new("x", PlanFormat::Xml, "X", None)
            .scalar("name", "name", BuiltinType::String)
            .build();
        assert!(matches!(
            plan,
            Err(PlanError::InvalidWire { plan_id, detail })
                if plan_id.as_deref() == Some("x") && detail.contains("xml plan builder")
        ));
        let plan = PlanBuilder::new("x", PlanFormat::Json, "X", None)
            .xml_row(XmlRow::of_kind(XmlRowKind::Scalar))
            .build();
        assert!(matches!(
            plan,
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("key-value plan builder")
        ));
    }
}
