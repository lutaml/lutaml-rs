//! YAML and JSON key-value plan lanes through the yeptris kernels.

use super::convert::{from_yeptris, to_yeptris};
use super::gate_lane;
use crate::executor::{EmissionLane, ExecutionError, Executor, HydratedDocument, HydrationLane};
use crate::plan::{PlanFormat, PlanGraph};

fn invalid(error: impl ToString) -> ExecutionError {
    ExecutionError::InvalidInput {
        detail: error.to_string(),
    }
}

fn fallback(plan_id: &str, detail: impl Into<String>) -> ExecutionError {
    ExecutionError::Fallback {
        plan_id: plan_id.to_owned(),
        detail: detail.into(),
    }
}

/// The YAML lane (yeptris parse/emit kernels).
#[derive(Clone, Copy, Debug, Default)]
pub struct YamlLane;

impl HydrationLane for YamlLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Yaml
    }

    fn family(&self) -> &'static str {
        "yeptris"
    }

    fn hydrate_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        input: &[u8],
    ) -> Result<HydratedDocument, ExecutionError> {
        gate_lane(executor, graph, plan_id)?;
        let document = yeptris::Document::parse(input).map_err(invalid)?;
        let lane_value = yeptris::Value::from_document(&document).map_err(invalid)?;
        let neutral = from_yeptris(&lane_value).map_err(|detail| fallback(plan_id, detail))?;
        executor.hydrate(graph, plan_id, &neutral)
    }
}

impl EmissionLane for YamlLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Yaml
    }

    fn family(&self) -> &'static str {
        "yeptris"
    }

    fn emit_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<Vec<u8>, ExecutionError> {
        gate_lane(executor, graph, plan_id)?;
        let neutral = executor.emit(graph, plan_id, document)?;
        let lane_value = to_yeptris(&neutral).map_err(|detail| fallback(plan_id, detail))?;
        let text = yeptris::to_string(&lane_value).map_err(invalid)?;
        Ok(text.into_bytes())
    }
}

/// The JSON lane (yeptris JSON parse/serialize kernels).
#[derive(Clone, Copy, Debug, Default)]
pub struct JsonLane;

impl HydrationLane for JsonLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Json
    }

    fn family(&self) -> &'static str {
        "yeptris"
    }

    fn hydrate_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        input: &[u8],
    ) -> Result<HydratedDocument, ExecutionError> {
        gate_lane(executor, graph, plan_id)?;
        let text = std::str::from_utf8(input).map_err(invalid)?;
        let lane_value = yeptris::json::parse(text).map_err(invalid)?;
        let neutral = from_yeptris(&lane_value).map_err(|detail| fallback(plan_id, detail))?;
        executor.hydrate(graph, plan_id, &neutral)
    }
}

impl EmissionLane for JsonLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Json
    }

    fn family(&self) -> &'static str {
        "yeptris"
    }

    fn emit_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<Vec<u8>, ExecutionError> {
        gate_lane(executor, graph, plan_id)?;
        let neutral = executor.emit(graph, plan_id, document)?;
        let lane_value = to_yeptris(&neutral).map_err(|detail| fallback(plan_id, detail))?;
        let text = yeptris::json::serialize(&lane_value).map_err(invalid)?;
        Ok(text.into_bytes())
    }
}
