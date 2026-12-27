//! Start and publish one observed pane replacement under a live mux mutation.
use super::{Mux, environment::observe_launch_pane};
use reverie_contracts::{
    js_json::Value,
    terminal_lane_v1::{Outcome, PanePid, Refusal, Respawn, RespawnMode, Respawned, Text},
};
use reverie_host::tmux_launch::{self, PaneLaunch};
use tokio::time::{Duration, sleep, timeout};

const FIRST_PANE_READ: Duration = Duration::from_millis(100);
// Leave time to deliver the outcome before the console abandons its lane request.
const RESPAWN_DEADLINE: Duration = Duration::from_secs(11);

impl Mux {
    pub(super) async fn respawn(&self, request: Respawn) -> Result<Outcome, Refusal> {
        timeout(RESPAWN_DEADLINE, self.respawn_once(request))
            .await
            .unwrap_or(Ok(Outcome::Respawned(None)))
    }

    async fn respawn_once(&self, request: Respawn) -> Result<Outcome, Refusal> {
        let Text::Inline(program) = request.program else {
            return Err(Refusal::INVALID);
        };
        let original = self
            .registry()
            .sessions
            .mutation_target(&request.mutation)?;
        let owner = request
            .owner
            .map(|name| Value::String(name.encode_utf16().collect()));
        if original.registration != request.registration
            || original.record.get("owner") != owner.as_ref()
        {
            return Err(Refusal::REPLACED);
        }
        let only_if_dead = match request.mode {
            RespawnMode::WorkerViewer | RespawnMode::DeadOnly => true,
            RespawnMode::Force => false,
        };
        let socket = self.0.host.socket_name();
        let Some(pane) = observe_launch_pane(socket, &original, only_if_dead).await? else {
            return Ok(Outcome::Respawned(None));
        };
        let launch = PaneLaunch {
            program,
            only_if_dead,
            boxed: request.boxed,
            environment: request.environment.into_iter().collect(),
        };
        let issued = {
            let mut registry = self.registry();
            registry
                .sessions
                .begin_respawn(&request.mutation, &original)?;
            tmux_launch::start_respawn(socket, &pane, launch)
        };
        let Some(issued) = issued else {
            return Ok(Outcome::Respawned(None));
        };
        if !issued.confirmed().await {
            return Ok(Outcome::Respawned(None));
        }
        sleep(FIRST_PANE_READ).await;
        let Some(pid) = pane
            .replacement_pid(socket)
            .await
            .and_then(PanePid::try_new)
        else {
            return Ok(Outcome::Respawned(None));
        };
        let registration = {
            let mut registry = self.registry();
            let registration =
                registry
                    .sessions
                    .respawned(&request.mutation, &original, pid.get())?;
            registry.exits.clear(pane.name());
            self.save(&registry);
            registration
        };
        self.changed();
        Ok(Outcome::Respawned(Some(Respawned { registration, pid })))
    }
}
