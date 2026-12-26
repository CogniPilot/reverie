use super::{
    OfficePaneOperation, OfficeSessionTerminal,
    mux_startup::{observation, respawn_result},
};
use crate::node::provider_preparation::{OfficePreparationDriver, OfficePreparationTurn};
use crate::node::session_effects::drive;
use napi::{Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction};
use napi_derive::napi;
use reverie_core::{
    live_sessions::effects::{Driver, Turn},
    session_terminal::{
        SessionTerminal,
        mux_restart::{
            MuxRestart, MuxRestartAction, MuxRestartKind, RestartCommand, RestartEffect,
            RestartObservation,
        },
        mux_startup::MuxRespawnResult,
    },
};

#[napi]
pub struct OfficeMuxRestart(MuxRestart);

#[napi]
pub struct OfficeMuxRestartDriver(Driver<RestartEffect>);

#[napi]
pub struct OfficeMuxRestartTurn(Turn<RestartEffect>);

#[napi(object, object_to_js = false)]
pub struct OfficeRestartObservation {
    pub current: bool,
    pub may_dispatch: bool,
    pub owner_stop: bool,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRestartCommand {
    Force,
    DeadOnly,
    ConfirmPane,
    PublishHooks,
    RefuseHooks,
    Continue,
}

type InstalledEffects =
    ThreadsafeFunction<OfficeMuxRestartTurn, Promise<bool>, OfficeMuxRestartTurn, Status, false>;

#[napi]
impl OfficeMuxRestartDriver {
    #[napi]
    pub async fn run(&self, effect: InstalledEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficeMuxRestartTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
impl OfficeMuxRestartTurn {
    #[napi(getter)]
    pub fn dispatching(&self) -> bool {
        self.0.effect() == RestartEffect::Respawn
    }
}

#[napi]
impl OfficeMuxRestart {
    #[napi(getter)]
    pub fn action(&self) -> String {
        action_name(self.0.action()).into()
    }
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn plan_mux_restart(
        &self,
        operation: &OfficePaneOperation,
        kind: String,
        pane: String,
        owner_stop: bool,
    ) -> Option<OfficeMuxRestart> {
        let kind = match kind.as_str() {
            "force" => MuxRestartKind::Force,
            "automatic-dead" => MuxRestartKind::AutomaticDead,
            "owner-dead" => MuxRestartKind::OwnerDead,
            _ => return None,
        };
        Some(OfficeMuxRestart(self.terminal.plan_mux_restart(
            &operation.operation,
            kind,
            observation(&pane),
            owner_stop,
        )))
    }

    #[napi]
    pub fn can_dispatch_mux_restart(&self, plan: &OfficeMuxRestart, owner_stop: bool) -> bool {
        self.terminal.can_dispatch_mux_restart(&plan.0, owner_stop)
    }

    #[napi]
    pub fn reserve_mux_restart_preparation(
        &self,
        plan: &mut OfficeMuxRestart,
        owner_stop: bool,
    ) -> Option<OfficePreparationDriver> {
        self.terminal
            .reserve_mux_restart_preparation(&mut plan.0, owner_stop)
            .map(OfficePreparationDriver)
    }

    #[napi]
    pub fn authorize_mux_restart_preparation(
        &self,
        plan: &mut OfficeMuxRestart,
        turn: &OfficePreparationTurn,
        owner_stop: bool,
        admitted: bool,
    ) -> bool {
        self.terminal
            .authorize_mux_restart_preparation(&mut plan.0, &turn.0, owner_stop, admitted)
    }

    #[napi]
    pub fn reserve_mux_restart_execution(
        &self,
        plan: &mut OfficeMuxRestart,
        owner_stop: bool,
    ) -> Option<OfficeMuxRestartDriver> {
        self.terminal
            .reserve_mux_restart_execution(&mut plan.0, owner_stop)
            .map(OfficeMuxRestartDriver)
    }

    #[napi]
    pub fn authorize_mux_restart_turn(
        &mut self,
        plan: &mut OfficeMuxRestart,
        turn: &OfficeMuxRestartTurn,
        observation: OfficeRestartObservation,
    ) -> Option<OfficeRestartCommand> {
        let observation = RestartObservation {
            current: observation.current,
            may_dispatch: observation.may_dispatch,
            owner_stop: observation.owner_stop,
        };
        self.terminal
            .authorize_mux_restart_turn(&mut plan.0, &turn.0, observation)
            .map(command)
    }

    #[napi]
    pub fn observe_mux_restart(
        &self,
        plan: &mut OfficeMuxRestart,
        pid: Option<f64>,
        attempted: bool,
        confirm_pane: bool,
        original_current: bool,
    ) {
        self.terminal.observe_mux_restart(
            &mut plan.0,
            respawn_result(pid, attempted),
            confirm_pane,
            original_current,
        );
    }

    #[napi]
    pub fn confirm_mux_restart_pane(&self, plan: &mut OfficeMuxRestart, original_current: bool) {
        self.terminal
            .confirm_mux_restart_pane(&mut plan.0, original_current);
    }

    #[napi]
    pub fn settle_mux_restart_publication(
        &mut self,
        plan: &mut OfficeMuxRestart,
        published: bool,
        original_current: bool,
    ) {
        self.terminal
            .settle_mux_restart_publication(&mut plan.0, published, original_current);
    }

    #[napi]
    pub fn mux_restart_outcome(&self, plan: &OfficeMuxRestart) -> Option<String> {
        plan.0.outcome().map(result_name).map(Into::into)
    }

    #[napi]
    pub fn abort_mux_restart(
        &self,
        plan: &mut OfficeMuxRestart,
        pid: Option<f64>,
        attempted: bool,
    ) -> String {
        result_name(SessionTerminal::abort_mux_restart(
            &mut plan.0,
            respawn_result(pid, attempted),
        ))
        .into()
    }
}

fn action_name(action: MuxRestartAction) -> &'static str {
    match action {
        MuxRestartAction::Force => "force",
        MuxRestartAction::DeadOnly => "dead-only",
        MuxRestartAction::Live => "live",
        MuxRestartAction::Refused => "refused",
    }
}

fn command(effect: RestartCommand) -> OfficeRestartCommand {
    match effect {
        RestartCommand::Force => OfficeRestartCommand::Force,
        RestartCommand::DeadOnly => OfficeRestartCommand::DeadOnly,
        RestartCommand::ConfirmPane => OfficeRestartCommand::ConfirmPane,
        RestartCommand::PublishHooks => OfficeRestartCommand::PublishHooks,
        RestartCommand::RefuseHooks => OfficeRestartCommand::RefuseHooks,
        RestartCommand::Continue => OfficeRestartCommand::Continue,
    }
}

fn result_name(result: MuxRespawnResult) -> &'static str {
    match result {
        MuxRespawnResult::Confirmed => "confirmed",
        MuxRespawnResult::Refused => "refused",
        MuxRespawnResult::Unconfirmed => "unconfirmed",
    }
}
