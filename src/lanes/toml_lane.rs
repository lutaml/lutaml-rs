//! TOML key-value plan lane through the teptris kernel.

use super::convert::{from_teptris, to_teptris};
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

/// The TOML lane (teptris load/dump kernels).
#[derive(Clone, Copy, Debug, Default)]
pub struct TomlLane;

impl HydrationLane for TomlLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Toml
    }

    fn family(&self) -> &'static str {
        "teptris"
    }

    fn hydrate_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        input: &[u8],
    ) -> Result<HydratedDocument, ExecutionError> {
        gate_lane(executor, graph, plan_id)?;
        let lane_value = teptris::loads(input).map_err(invalid)?;
        let neutral = from_teptris(&lane_value).map_err(|detail| fallback(plan_id, detail))?;
        executor.hydrate(graph, plan_id, &neutral)
    }
}

impl EmissionLane for TomlLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Toml
    }

    fn family(&self) -> &'static str {
        "teptris"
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
        let lane_value = to_teptris(&neutral).map_err(|detail| fallback(plan_id, detail))?;
        let text = teptris::dump(&lane_value).map_err(invalid)?;
        Ok(text.into_bytes())
    }
}
