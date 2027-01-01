use super::{OfficePaneOperation, OfficeSessionTerminal};
use napi::{
    Error, Result, Status,
    bindgen_prelude::{Env, Object, Promise},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::session_terminal::mux_startup::{
    MuxFallbackAction, MuxFallbackEvidence, MuxRespawnResult, MuxStartup, MuxStartupAction,
    MuxStartupAdmission, MuxStartupClient, MuxStartupDelivery, MuxStartupPane, MuxStartupRefusal,
};
use std::{
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

type InstalledEffects = ThreadsafeFunction<String, Promise<bool>, String, Status, false>;

struct StartupExecution {
    plan: MuxStartup,
    issued: Option<MuxStartupAction>,
}

#[napi]
pub struct OfficeMuxStartup {
    pending: AtomicBool,
    execution: Mutex<StartupExecution>,
}

impl OfficeMuxStartup {
    fn new(plan: MuxStartup) -> Self {
        Self {
            pending: AtomicBool::new(true),
            execution: Mutex::new(StartupExecution { plan, issued: None }),
        }
    }

    fn execution(&self) -> MutexGuard<'_, StartupExecution> {
        self.execution
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn during<T>(
        &self,
        commands: &[MuxStartupAction],
        apply: impl FnOnce(&mut MuxStartup) -> T,
    ) -> Option<T> {
        let mut execution = self.execution();
        execution
            .issued
            .filter(|current| commands.contains(current))
            .map(|_| apply(&mut execution.plan))
    }
}

#[napi]
impl OfficeMuxStartup {
    #[napi]
    pub async fn run(&self, effect: InstalledEffects) -> Result<bool> {
        if !self.pending.swap(false, Ordering::AcqRel) {
            return Ok(false);
        }
        self.drive(&effect).await
    }
}

impl OfficeMuxStartup {
    async fn drive(&self, effect: &InstalledEffects) -> Result<bool> {
        use MuxStartupAction::{
            Attach, Complete, ConfirmHeldViewer, Create, Recreate, Refused, Respawn, Unsettled,
        };
        let mut previous = None;
        loop {
            let (action, deadline) = {
                let execution = self.execution();
                (
                    execution.plan.action(),
                    execution.plan.attachment_ready_at(),
                )
            };
            if previous == Some(action) {
                return Ok(false);
            }
            let name = match action {
                Attach => "attach",
                ConfirmHeldViewer => "confirm-held-viewer",
                Respawn => "respawn",
                Create => "create",
                Recreate => "recreate",
                Refused(reason) => refusal_name(reason),
                Complete => return Ok(true),
                Unsettled => return Ok(false),
            };
            if let Some(ready_at) = deadline {
                tokio::time::sleep_until(tokio::time::Instant::from_std(ready_at)).await;
            }
            if !self.apply_effect(effect, action, name).await? {
                return Ok(false);
            }
            previous = Some(action);
        }
    }

    async fn apply_effect(
        &self,
        effect: &InstalledEffects,
        action: MuxStartupAction,
        name: &str,
    ) -> Result<bool> {
        self.execution().issued = Some(action);
        let result = match effect.call_async_catch(name.into()).await {
            Ok(completion) => completion.await,
            Err(error) => Err(error),
        };
        self.execution().issued = None;
        result
    }
}

const CREATION: &[MuxStartupAction] = &[MuxStartupAction::Create, MuxStartupAction::Recreate];

fn refusal_name(reason: MuxStartupRefusal) -> &'static str {
    match reason {
        MuxStartupRefusal::UnconfirmedPane => "unconfirmed-pane",
        MuxStartupRefusal::ProviderHeld => "provider-held",
        MuxStartupRefusal::OwnerStopHeld => "owner-stop-held",
        MuxStartupRefusal::ViewerEndpoint => "viewer-endpoint",
        MuxStartupRefusal::UnconfirmedRespawn => "unconfirmed-respawn",
        MuxStartupRefusal::Changed => "changed",
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeMuxStartupAdmission {
    pub pane: Option<String>,
    pub provider: bool,
    pub boxed_viewer: bool,
    pub owner_stop: bool,
    pub attach_only: bool,
}

#[napi(object, object_to_js = false)]
pub struct OfficeMuxFallbackEvidence {
    pub target: String,
    pub original: Option<String>,
    pub provider: bool,
    pub owner_stop: bool,
    pub original_transport_required: bool,
    pub dispatch_attempted: bool,
}

#[napi(object, object_from_js = false)]
pub struct OfficeMuxStartupAttachment {
    pub restored: bool,
    pub respawned: bool,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeMuxStartupClient {
    Original,
    Vacant,
    Changed,
}

#[napi(
    discriminant = "kind",
    discriminant_case = "lowercase",
    object_from_js = false
)]
pub enum OfficeMuxStartupDelivery {
    Direct,
    Attached { restored: bool, respawned: bool },
    Changed,
}

pub(super) fn observation(pane: &str) -> MuxStartupPane {
    match pane {
        "live" => MuxStartupPane::Live,
        "dead" => MuxStartupPane::Dead,
        "missing" => MuxStartupPane::Missing,
        _ => MuxStartupPane::Unknown,
    }
}

pub(super) fn respawn_result(pid: Option<f64>, attempted: bool) -> MuxRespawnResult {
    match pid {
        Some(pid) if (1. ..=f64::from(i32::MAX)).contains(&pid) && pid.fract() == 0. => {
            MuxRespawnResult::Confirmed
        }
        None if !attempted => MuxRespawnResult::Refused,
        _ => MuxRespawnResult::Unconfirmed,
    }
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn plan_mux_startup(
        &mut self,
        operation: &OfficePaneOperation,
        admission: OfficeMuxStartupAdmission,
    ) -> Option<OfficeMuxStartup> {
        let pane = admission.pane.as_deref().map(observation);
        let context = MuxStartupAdmission {
            provider: admission.provider,
            boxed_viewer: admission.boxed_viewer,
            owner_stop: admission.owner_stop,
            attach_only: admission.attach_only,
        };
        self.terminal
            .plan_mux_startup(&operation.operation, pane, context)
            .map(OfficeMuxStartup::new)
    }

    #[napi]
    pub fn confirm_mux_startup_view(&self, plan: &OfficeMuxStartup, pane: String) -> bool {
        plan.during(&[MuxStartupAction::ConfirmHeldViewer], |plan| {
            self.terminal
                .confirm_mux_startup_view(plan, observation(&pane))
        }) == Some(true)
    }

    #[napi]
    pub fn take_mux_startup_respawn(&self, plan: &OfficeMuxStartup, owner_stop: bool) -> bool {
        plan.during(&[MuxStartupAction::Respawn], |plan| {
            self.terminal.take_mux_startup_respawn(plan, owner_stop)
        }) == Some(true)
    }

    #[napi]
    pub fn settle_mux_startup_respawn(
        &self,
        plan: &OfficeMuxStartup,
        pid: Option<f64>,
        attempted: bool,
    ) -> Option<bool> {
        let result = respawn_result(pid, attempted);
        plan.during(&[MuxStartupAction::Respawn], |plan| {
            self.terminal
                .settle_mux_startup_respawn(plan, result, Instant::now())
        })
        .filter(|settled| *settled)
        .map(|_| result == MuxRespawnResult::Confirmed)
    }

    /// Keep a key for the adapter's handle pair, never a reference back
    /// through the manager's listeners to this session.
    #[napi(getter)]
    pub fn mux_slot<'env>(&self, env: &'env Env) -> Result<Option<Object<'env>>> {
        self.mux_slot
            .as_ref()
            .map(|slot| slot.get_value(env))
            .transpose()
    }

    /// Withdrawal also issues a fresh key. Returning to an empty slot
    /// cannot revive a lock held by an earlier caller.
    #[napi]
    pub fn replace_mux_slot<'env>(
        &mut self,
        env: &'env Env,
        original: Option<Object<'env>>,
        creation: Option<&OfficeMuxStartup>,
    ) -> Result<Object<'env>> {
        let current = match (self.mux_slot.as_ref(), original) {
            (Some(active), Some(expected)) => {
                env.strict_equals(active.get_value(env)?, expected)?
            }
            (None, None) => true,
            _ => false,
        };
        if !current {
            return Err(Error::from_reason("The original mux binding changed"));
        }
        let key = Object::new(env)?;
        let slot = key.create_ref()?;
        if let Some(creation) = creation {
            if creation.during(CREATION, |plan| {
                self.terminal.acknowledge_mux_startup_creation(plan)
            }) != Some(true)
            {
                slot.unref(env)?;
                return Err(Error::from_reason("The pending mux creation changed"));
            }
        } else {
            self.terminal.replace_mux_binding();
        }
        if let Some(previous) = self.mux_slot.replace(slot) {
            previous.unref(env)?;
        }
        Ok(key)
    }

    #[napi]
    pub fn take_mux_startup_creation(
        &self,
        plan: &OfficeMuxStartup,
        pane: Option<String>,
        owner_stop: bool,
    ) -> Option<String> {
        plan.during(CREATION, |plan| {
            self.terminal.take_mux_startup_creation(
                plan,
                pane.as_deref().map(observation),
                owner_stop,
            )
        })
        .unwrap_or(Err(MuxStartupRefusal::Changed))
        .err()
        .map(refusal_name)
        .map(Into::into)
    }

    #[napi]
    pub fn take_mux_startup_fallback(
        &self,
        plan: &OfficeMuxStartup,
        request: OfficeMuxFallbackEvidence,
    ) -> String {
        let evidence = MuxFallbackEvidence {
            target: observation(&request.target),
            original: request.original.as_deref().map(observation),
            provider: request.provider,
            owner_stop: request.owner_stop,
            original_transport_required: request.original_transport_required,
            dispatch_attempted: request.dispatch_attempted,
        };
        match plan
            .during(CREATION, |plan| {
                self.terminal.take_mux_startup_fallback(plan, evidence)
            })
            .unwrap_or(MuxFallbackAction::Refused)
        {
            MuxFallbackAction::Direct => "direct",
            MuxFallbackAction::Refused => "refused",
            MuxFallbackAction::UnconfirmedPane => "unconfirmed-pane",
        }
        .into()
    }

    #[napi]
    pub fn take_mux_startup_attachment(
        &self,
        plan: &OfficeMuxStartup,
    ) -> Option<OfficeMuxStartupAttachment> {
        let attachment = plan
            .during(&[MuxStartupAction::Attach], |plan| {
                self.terminal
                    .take_mux_startup_attachment(plan, Instant::now())
            })
            .flatten()?;
        Some(OfficeMuxStartupAttachment {
            restored: attachment.restored,
            respawned: attachment.respawned,
        })
    }

    #[napi]
    pub fn acknowledge_mux_startup_attachment(&self, plan: &OfficeMuxStartup) -> bool {
        plan.during(&[MuxStartupAction::Attach], |plan| {
            self.terminal.acknowledge_mux_startup_attachment(plan)
        }) == Some(true)
    }

    #[napi]
    pub fn take_mux_startup_delivery(
        &mut self,
        env: &Env,
        plan: &OfficeMuxStartup,
        client: OfficeMuxStartupClient,
    ) -> Result<OfficeMuxStartupDelivery> {
        let client = match client {
            OfficeMuxStartupClient::Original => MuxStartupClient::Original,
            OfficeMuxStartupClient::Vacant => MuxStartupClient::Vacant,
            OfficeMuxStartupClient::Changed => MuxStartupClient::Changed,
        };
        let mut execution = plan.execution();
        if execution.issued.is_some() {
            return Ok(OfficeMuxStartupDelivery::Changed);
        }
        Ok(
            match self
                .terminal
                .take_mux_startup_delivery(&mut execution.plan, client)
            {
                Some(MuxStartupDelivery::Direct) => {
                    let slot = Object::new(env)?.create_ref()?;
                    if let Some(previous) = self.mux_slot.replace(slot) {
                        previous.unref(env)?;
                    }
                    OfficeMuxStartupDelivery::Direct
                }
                Some(MuxStartupDelivery::Attached(viewer)) => OfficeMuxStartupDelivery::Attached {
                    restored: viewer.restored,
                    respawned: viewer.respawned,
                },
                None => OfficeMuxStartupDelivery::Changed,
            },
        )
    }
}
