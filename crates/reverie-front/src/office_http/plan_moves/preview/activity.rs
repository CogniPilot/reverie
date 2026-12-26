//! Observe the exact live pane and read its bounded activity report.
use super::{Preview, Problem, SOURCE_CHANGED};
use reverie_contracts::{
    boxed_provider::{Observation, PlanActivity, Probe},
    docker_worker_source::StockProvider,
};
use reverie_core::ids::{ContainerId, NativeOperationId, ProfileSessionId};
use reverie_host::plan_source_observation::LiveActivity;

impl Preview<'_> {
    pub(super) async fn activity(&self) -> Result<Option<LiveActivity>, Problem> {
        let retained = &self.selected.source.worker;
        let binding = retained.worker.binding();
        let stock = StockProvider::from_mode(&self.selected.source.mode).ok_or(SOURCE_CHANGED)?;
        let probe = Probe {
            session: ProfileSessionId::parse(&binding.session_id).map_err(|_| SOURCE_CHANGED)?,
            operation: NativeOperationId::parse(retained.worker.operation())
                .map_err(|_| SOURCE_CHANGED)?,
            hooks: stock.hooks(),
            namespace: retained.namespace,
        };
        let container = ContainerId::parse(&binding.container_id).map_err(|_| SOURCE_CHANGED)?;
        let observe = probe
            .observe_arguments(&container)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let Some(wire) = self.command(observe).await? else {
            return Ok(None);
        };
        let Ok(Observation::Live(pane)) = Observation::decode(&wire, probe.hooks) else {
            return Ok(None);
        };
        let activity = self
            .command(probe.plan_activity_arguments(&container, &pane))
            .await?
            .as_deref()
            .and_then(PlanActivity::decode)
            .unwrap_or(PlanActivity::Unconfirmed);
        Ok(Some(LiveActivity {
            pane: wire,
            activity,
        }))
    }
}
