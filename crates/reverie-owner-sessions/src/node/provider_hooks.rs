//! Node's provider launcher supplies observations to the Rust hook authority.
use super::provider_launch::OfficeProviderLaunch;
use super::provider_preparation::{OfficePreparationDriver, OfficePreparationTurn};
use super::session_effects::drive;
use super::session_terminal::{
    OfficeSessionStartKind, OfficeSessionStartObservation, OfficeSessionStartRefusal,
    OfficeSessionTerminal,
};
use napi::{
    Error, Status,
    bindgen_prelude::{ClassInstance, Either, Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::provider_launch::{LaunchPath, LaunchPlacement};
use reverie_core::{
    live_sessions::effects::{Driver, Turn},
    provider_hooks::{
        Admission, Approval, Authority, Capability, Configuration, Dispatch, Generation,
        ManagedPollAdmission, ManagedPollLease, Publication, PublicationScope, Report, Settlement,
        StoppedPublication, Supervisor, WorkspaceCompletionEffect, WorkspaceLaunchEffect,
        WorkspacePreparation, WorkspaceStart, WorkspaceStartFailure, WorkspaceStartStep,
    },
};
use reverie_store::hook_secret::HookSecret;
use std::path::Path;

#[napi]
pub fn office_boxed_claude_hook_settings() -> napi::Result<String> {
    serde_json::to_string(&reverie_contracts::office_hook::boxed_claude_settings())
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub struct OfficeHookCredential {
    secret: HookSecret,
}

#[napi]
impl OfficeHookCredential {
    #[napi(constructor)]
    pub fn new(root: String) -> napi::Result<Self> {
        let secret = HookSecret::load_or_create(Path::new(&root))
            .map_err(|error| Error::from_reason(error.to_string()))?;
        Ok(Self { secret })
    }

    #[napi(getter)]
    pub fn value(&self) -> String {
        self.secret.value().to_owned()
    }

    #[napi]
    pub fn matches(&self, presented: Option<String>) -> bool {
        presented.is_some_and(|presented| self.secret.matches(presented.as_bytes()))
    }
}

#[napi]
pub struct OfficeHookAuthority {
    pub(super) authority: Authority,
    pub(super) placement: LaunchPlacement,
}

#[napi(object, object_to_js = false)]
pub struct OfficeHookStart {
    pub docker_launch: bool,
    pub worker_socket: Option<String>,
}

#[napi]
pub struct OfficeHookPublication(Publication);

#[napi]
pub struct OfficeStoppedHookPublication(StoppedPublication);

#[napi]
pub struct OfficeHookDispatch {
    dispatch: Dispatch,
}

#[napi]
pub struct OfficeWorkspaceHookPreparation(WorkspacePreparation);

impl OfficeWorkspaceHookPreparation {
    pub(super) fn observed(workspace: Vec<u16>, configuration: Configuration) -> Self {
        Self(WorkspacePreparation::new(workspace, configuration))
    }
}

#[napi]
impl OfficeWorkspaceHookPreparation {
    #[napi(factory)]
    pub fn without_publication(workspace: Utf16String, opted_out: bool) -> Self {
        let configuration = if opted_out {
            Configuration::OptedOut
        } else {
            Configuration::Unknown
        };
        Self::observed(workspace.to_vec(), configuration)
    }

    #[napi]
    pub fn consume(&self, workspace: Utf16String) -> String {
        configuration_name(self.0.consume(&workspace)).to_owned()
    }
}

#[napi]
pub struct OfficeWorkspaceStart(WorkspaceStart);

#[napi]
pub struct OfficeWorkspaceLaunchDriver(Driver<WorkspaceLaunchEffect>);

#[napi]
pub struct OfficeWorkspaceLaunchTurn(Turn<WorkspaceLaunchEffect>);

#[napi(string_enum = "kebab-case")]
pub enum OfficeWorkspaceLaunchEffect {
    Prepare,
    Mux,
    Direct,
    RetainedPane,
    Complete,
}

type WorkspaceLaunchCallback = ThreadsafeFunction<
    OfficeWorkspaceLaunchTurn,
    Promise<bool>,
    OfficeWorkspaceLaunchTurn,
    Status,
    false,
>;

#[napi]
impl OfficeWorkspaceLaunchDriver {
    #[napi]
    pub async fn run(&self, effect: WorkspaceLaunchCallback) -> napi::Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficeWorkspaceLaunchTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
impl OfficeWorkspaceLaunchTurn {
    #[napi(getter)]
    pub fn effect(&self) -> OfficeWorkspaceLaunchEffect {
        match self.0.effect() {
            WorkspaceLaunchEffect::Prepare => OfficeWorkspaceLaunchEffect::Prepare,
            WorkspaceLaunchEffect::Mux => OfficeWorkspaceLaunchEffect::Mux,
            WorkspaceLaunchEffect::Direct => OfficeWorkspaceLaunchEffect::Direct,
            WorkspaceLaunchEffect::RetainedPane => OfficeWorkspaceLaunchEffect::RetainedPane,
            WorkspaceLaunchEffect::Complete => OfficeWorkspaceLaunchEffect::Complete,
        }
    }
}

#[napi]
pub struct OfficeWorkspaceCompletionDriver(Driver<WorkspaceCompletionEffect>);

#[napi]
pub struct OfficeWorkspaceCompletionTurn(Turn<WorkspaceCompletionEffect>);

#[napi(object, object_from_js = false)]
pub struct OfficeWorkspaceCompletion {
    pub step: OfficeWorkspaceStartStep,
    pub driver: Option<OfficeWorkspaceCompletionDriver>,
}

type WorkspaceCompletionCallback = ThreadsafeFunction<
    OfficeWorkspaceCompletionTurn,
    Promise<bool>,
    OfficeWorkspaceCompletionTurn,
    Status,
    false,
>;

#[napi]
impl OfficeWorkspaceCompletionDriver {
    #[napi]
    pub async fn run(&self, effect: WorkspaceCompletionCallback) -> napi::Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficeWorkspaceCompletionTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
pub struct OfficeManagedPollLease(ManagedPollLease);

#[napi]
impl OfficeManagedPollLease {
    #[napi(getter)]
    pub fn generation(&self) -> String {
        self.0.generation().to_owned()
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeManagedPollStatus {
    Closed,
    Wait,
    Open,
}

#[napi(object, object_from_js = false)]
pub struct OfficeManagedPollAdmission {
    pub status: OfficeManagedPollStatus,
    pub lease: Option<OfficeManagedPollLease>,
}

impl From<ManagedPollAdmission> for OfficeManagedPollAdmission {
    fn from(admission: ManagedPollAdmission) -> Self {
        let (status, lease) = match admission {
            ManagedPollAdmission::Closed => (OfficeManagedPollStatus::Closed, None),
            ManagedPollAdmission::Wait => (OfficeManagedPollStatus::Wait, None),
            ManagedPollAdmission::Open(lease) => (
                OfficeManagedPollStatus::Open,
                Some(OfficeManagedPollLease(lease)),
            ),
        };
        Self { status, lease }
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeWorkspaceStartStep {
    Complete,
    ObservePane,
    Publish,
    Stopped,
    Changed,
    ProviderUnconfirmed,
    AttachmentUnconfirmed,
}

impl From<WorkspaceStartStep> for OfficeWorkspaceStartStep {
    fn from(step: WorkspaceStartStep) -> Self {
        match step {
            WorkspaceStartStep::Complete => Self::Complete,
            WorkspaceStartStep::ObservePane => Self::ObservePane,
            WorkspaceStartStep::Publish => Self::Publish,
            WorkspaceStartStep::Stopped => Self::Stopped,
            WorkspaceStartStep::Changed => Self::Changed,
            WorkspaceStartStep::ProviderUnconfirmed => Self::ProviderUnconfirmed,
            WorkspaceStartStep::AttachmentUnconfirmed => Self::AttachmentUnconfirmed,
        }
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeWorkspaceStartFailure {
    Stopped,
    ProviderUnconfirmed,
    Refused,
}

#[napi(object)]
pub struct OfficeHookPublicationEffects {
    pub initial: bool,
    pub local_mux: bool,
}

#[napi(object)]
pub struct OfficeHookSettlement {
    pub succeeded: bool,
    pub fenced: bool,
    pub published: Option<OfficeHookPublicationEffects>,
}

impl From<Settlement> for OfficeHookSettlement {
    fn from(result: Settlement) -> Self {
        Self {
            succeeded: result.succeeded(),
            fenced: result.fenced(),
            published: match result {
                Settlement::Published { initial, local_mux } => {
                    Some(OfficeHookPublicationEffects { initial, local_mux })
                }
                Settlement::Confirmed | Settlement::Rejected { .. } => None,
            },
        }
    }
}

#[napi]
pub struct OfficeHookApproval(Approval);

#[napi]
impl OfficeHookApproval {
    #[napi(getter)]
    pub fn owner(&self) -> Option<Utf16String> {
        self.0.owner().map(|owner| owner.to_vec().into())
    }

    #[napi]
    pub fn same_epoch(&self, other: &OfficeHookApproval) -> bool {
        self.0.same_epoch(&other.0)
    }
}

#[napi]
impl OfficeHookAuthority {
    #[napi(getter)]
    pub fn initial_launch_bound(&self) -> bool {
        self.authority.initial_launch_bound()
    }

    #[napi]
    pub fn bind_initial_launch(&mut self, original: &mut OfficeHookPublication) -> bool {
        self.authority.bind_initial_launch(&mut original.0)
    }

    #[napi]
    pub fn check_initial_launch(&mut self, protocol_current: bool) -> bool {
        self.authority.check_initial_launch(protocol_current)
    }

    #[napi(getter)]
    pub fn epoch(&self) -> f64 {
        self.authority.epoch() as f64
    }

    #[napi(getter)]
    pub fn configuration(&self) -> String {
        configuration_name(self.authority.configuration()).to_owned()
    }

    #[napi(getter)]
    pub fn generation(&self) -> Option<String> {
        self.authority.generation().map(str::to_owned)
    }

    #[napi]
    pub fn fence(&mut self) {
        self.authority.fence();
    }

    #[napi]
    pub fn capture_publication(&self, follow_stopped: bool) -> OfficeHookPublication {
        let scope = if follow_stopped {
            PublicationScope::Recovery
        } else {
            PublicationScope::Runtime
        };
        OfficeHookPublication(self.authority.capture_publication(scope))
    }

    #[napi]
    pub fn publication_current(
        &self,
        publication: &mut OfficeHookPublication,
        transport_current: bool,
    ) -> bool {
        self.authority
            .publication_current(&mut publication.0, transport_current)
    }

    #[napi]
    pub fn fence_stopped_publication(&mut self) -> OfficeStoppedHookPublication {
        OfficeStoppedHookPublication(self.authority.fence_stopped_publication())
    }

    #[napi]
    pub fn stopped_publication_current(&self, stopped: &OfficeStoppedHookPublication) -> bool {
        self.authority.stopped_publication_current(&stopped.0)
    }

    #[napi]
    pub fn restore_attachment(&mut self) {
        self.authority.restore_attachment();
    }

    #[napi]
    pub fn attach_verified_worker(&mut self, generation: Option<String>) -> napi::Result<()> {
        let generation = generation.map(parse_generation).transpose()?;
        self.authority.attach_verified_worker(generation);
        Ok(())
    }

    #[napi]
    pub fn admit(
        &self,
        live: bool,
        mode_capability: Option<String>,
        presented: Option<String>,
    ) -> String {
        admission_name(self.authority.admit(
            live,
            capability(mode_capability.as_deref()),
            presented.as_deref(),
        ))
        .to_owned()
    }

    #[napi]
    pub fn capture_approval(
        &self,
        live: bool,
        mode_capability: Option<String>,
    ) -> Option<OfficeHookApproval> {
        self.authority
            .capture_approval(live, capability(mode_capability.as_deref()))
            .map(OfficeHookApproval)
    }

    #[napi]
    pub fn approval_current(
        &self,
        approval: &OfficeHookApproval,
        live: bool,
        mode_capability: Option<String>,
    ) -> bool {
        approval.0.current(
            &self.authority,
            live,
            capability(mode_capability.as_deref()),
        )
    }

    #[napi]
    pub fn admit_managed_poll(
        &self,
        live: bool,
        mode_capability: Option<String>,
        presented: Option<String>,
    ) -> OfficeManagedPollAdmission {
        self.authority
            .admit_managed_poll(
                live,
                capability(mode_capability.as_deref()),
                presented.as_deref(),
            )
            .into()
    }

    #[napi]
    pub fn managed_poll_current(
        &self,
        lease: &OfficeManagedPollLease,
        live: bool,
        mode_capability: Option<String>,
    ) -> bool {
        lease.0.current(
            &self.authority,
            live,
            capability(mode_capability.as_deref()),
        )
    }

    #[napi]
    pub fn retain_workspace_preparation(
        &mut self,
        preparation: Option<&OfficeWorkspaceHookPreparation>,
    ) {
        self.authority
            .retain_workspace_preparation(preparation.map(|preparation| &preparation.0));
    }

    #[napi]
    pub fn begin_workspace_start(
        &mut self,
        kind: OfficeSessionStartKind,
    ) -> Option<OfficeWorkspaceStart> {
        self.authority
            .begin_workspace_start(matches!(kind, OfficeSessionStartKind::Interactive))
            .map(OfficeWorkspaceStart)
    }

    #[napi]
    pub fn configure_workspace_start(
        &self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
        configuration: String,
    ) -> napi::Result<bool> {
        Ok(self
            .authority
            .configure_workspace_start(&mut start.0, parse_configuration(&configuration)?))
    }

    #[napi]
    pub fn configure_prepared_workspace_start(
        &mut self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
        workspace: Utf16String,
    ) -> bool {
        self.authority
            .configure_prepared_workspace_start(&mut start.0, &workspace)
    }

    #[napi]
    pub fn reserve_workspace_preparation(
        &self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
    ) -> Option<OfficePreparationDriver> {
        self.authority
            .reserve_workspace_preparation(&mut start.0)
            .map(OfficePreparationDriver)
    }

    #[napi]
    pub fn reserve_terminal_launch(
        &self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
        terminal: &OfficeSessionTerminal,
        observed: OfficeSessionStartObservation,
    ) -> Either<OfficeWorkspaceLaunchDriver, OfficeSessionStartRefusal> {
        match self.authority.reserve_workspace_launch(
            &mut start.0,
            &terminal.terminal,
            &observed.with_placement(&self.placement),
        ) {
            Ok(driver) => Either::A(OfficeWorkspaceLaunchDriver(driver)),
            Err(reason) => Either::B(reason.into()),
        }
    }

    #[napi]
    pub fn authorize_terminal_launch(
        &self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
        turn: &OfficeWorkspaceLaunchTurn,
        terminal: &OfficeSessionTerminal,
        observed: Option<OfficeSessionStartObservation>,
    ) -> Either<bool, OfficeSessionStartRefusal> {
        let observed = observed.map(|facts| facts.with_placement(&self.placement));
        match self.authority.authorize_workspace_launch(
            &mut start.0,
            &turn.0,
            &terminal.terminal,
            observed.as_ref(),
        ) {
            Ok(authorized) => Either::A(authorized),
            Err(reason) => Either::B(reason.into()),
        }
    }

    #[napi]
    pub fn authorize_workspace_preparation(
        &self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
        turn: &OfficePreparationTurn,
        terminal: &OfficeSessionTerminal,
        admitted: bool,
    ) -> bool {
        self.authority.authorize_workspace_preparation(
            &mut start.0,
            &turn.0,
            &terminal.terminal,
            admitted,
        )
    }

    #[napi]
    pub fn workspace_start_current(
        &self,
        start: ClassInstance<'_, OfficeWorkspaceStart>,
        preparing: bool,
    ) -> bool {
        self.authority.workspace_start_current(&start.0, preparing)
    }

    #[napi]
    pub fn finish_workspace_start(
        &mut self,
        start: ClassInstance<'_, OfficeWorkspaceStart>,
    ) -> bool {
        self.authority.finish_workspace_start(&start.0)
    }

    #[napi]
    pub fn reserve_workspace_completion(
        &self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
        ticket: Option<ClassInstance<'_, OfficeHookDispatch>>,
        publication: Option<ClassInstance<'_, OfficeProviderLaunch>>,
    ) -> OfficeWorkspaceCompletion {
        let (step, driver) = self.authority.reserve_workspace_completion(
            &mut start.0,
            ticket.as_deref().map(|ticket| &ticket.dispatch),
            publication.as_deref().map(|launch| &launch.publication),
        );
        OfficeWorkspaceCompletion {
            step: step.into(),
            driver: driver.map(OfficeWorkspaceCompletionDriver),
        }
    }

    #[napi]
    pub fn authorize_workspace_completion(
        &self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
        ticket: ClassInstance<'_, OfficeHookDispatch>,
        turn: &OfficeWorkspaceCompletionTurn,
        publication: Option<ClassInstance<'_, OfficeProviderLaunch>>,
    ) -> OfficeWorkspaceStartStep {
        self.authority
            .authorize_workspace_completion(
                &mut start.0,
                &ticket.dispatch,
                publication.as_deref().map(|launch| &launch.publication),
                &turn.0,
            )
            .into()
    }

    #[napi]
    pub fn abort_workspace_completion(
        &self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
        ticket: Option<ClassInstance<'_, OfficeHookDispatch>>,
        publication: Option<ClassInstance<'_, OfficeProviderLaunch>>,
    ) -> OfficeWorkspaceStartFailure {
        match self.authority.abort_workspace_completion(
            &mut start.0,
            ticket.as_deref().map(|ticket| &ticket.dispatch),
            publication.as_deref().map(|launch| &launch.publication),
        ) {
            WorkspaceStartFailure::Stopped => OfficeWorkspaceStartFailure::Stopped,
            WorkspaceStartFailure::ProviderUnconfirmed => {
                OfficeWorkspaceStartFailure::ProviderUnconfirmed
            }
            WorkspaceStartFailure::Refused => OfficeWorkspaceStartFailure::Refused,
        }
    }

    #[napi]
    pub fn workspace_start_retirement_current(
        &self,
        start: Option<ClassInstance<'_, OfficeWorkspaceStart>>,
    ) -> bool {
        self.authority
            .workspace_start_retirement_current(start.as_deref().map(|start| &start.0))
    }

    #[napi]
    pub fn retire_workspace_start(
        &mut self,
        mut start: ClassInstance<'_, OfficeWorkspaceStart>,
    ) -> bool {
        self.authority.retire_workspace_start(&mut start.0)
    }

    #[napi]
    pub fn stage(
        &self,
        start: &OfficeWorkspaceStart,
        observed: OfficeHookStart,
        terminal: &OfficeSessionTerminal,
    ) -> napi::Result<OfficeHookDispatch> {
        let configuration = self
            .authority
            .workspace_start_configuration(&start.0)
            .ok_or_else(|| Error::from_reason("Session launch generation changed"))?;
        self.stage_dispatch(
            configuration,
            self.start_path(observed, terminal)?,
            Some(&start.0),
        )
    }

    #[napi]
    pub fn stage_prompt(&mut self, socket: Option<String>) -> napi::Result<OfficeHookDispatch> {
        let path = self
            .placement
            .select_prompt(socket.as_deref())
            .ok_or_else(placement_changed)?;
        self.authority.retain_workspace_preparation(None);
        self.authority.fence();
        self.stage_dispatch(Configuration::OptedOut, path, None)
    }

    #[napi]
    pub fn stage_prepared_workspace(
        &self,
        workspace: Utf16String,
        preparation: Option<&OfficeWorkspaceHookPreparation>,
        observed: OfficeHookStart,
        terminal: &OfficeSessionTerminal,
    ) -> napi::Result<OfficeHookDispatch> {
        let path = self.start_path(observed, terminal)?;
        let configuration = preparation.map_or(Configuration::Unknown, |receipt| {
            receipt.0.consume(&workspace)
        });
        self.stage_dispatch(configuration, path, None)
    }

    #[napi]
    pub fn current(&self, ticket: ClassInstance<'_, OfficeHookDispatch>) -> bool {
        ticket.dispatch.current(&self.authority)
    }

    #[napi]
    pub fn claim_dispatch(
        &mut self,
        mut ticket: ClassInstance<'_, OfficeHookDispatch>,
        acknowledged: bool,
        mut publication: Option<ClassInstance<'_, OfficeProviderLaunch>>,
    ) -> napi::Result<bool> {
        let publication = publication
            .as_deref_mut()
            .map(|launch| &mut launch.publication);
        ticket
            .dispatch
            .begin(&mut self.authority, publication, acknowledged)
            .map_err(|error| Error::from_reason(error.message()))
    }

    #[napi]
    pub fn prepare_dispatch(
        &mut self,
        mut ticket: ClassInstance<'_, OfficeHookDispatch>,
        current: bool,
        mut publication: Option<ClassInstance<'_, OfficeProviderLaunch>>,
    ) -> bool {
        let publication = publication
            .as_deref_mut()
            .map(|launch| &mut launch.publication);
        ticket
            .dispatch
            .prepare(&mut self.authority, publication, current)
    }

    #[napi]
    pub fn can_adopt(&self, ticket: ClassInstance<'_, OfficeHookDispatch>) -> bool {
        ticket.dispatch.can_adopt(&self.authority)
    }

    #[napi]
    pub fn adopt(&self, mut ticket: ClassInstance<'_, OfficeHookDispatch>) -> bool {
        ticket.dispatch.adopt(&self.authority)
    }

    #[napi]
    pub fn begin_worker_pane_check(
        &self,
        mut ticket: ClassInstance<'_, OfficeHookDispatch>,
        pid: f64,
        returned_pid: Option<f64>,
    ) -> bool {
        ticket
            .dispatch
            .begin_worker_pane_check(&self.authority, pid, returned_pid)
    }

    #[napi]
    pub fn observe_worker_pane(
        &self,
        mut ticket: ClassInstance<'_, OfficeHookDispatch>,
        live_pid: Option<f64>,
        current: bool,
    ) -> bool {
        ticket
            .dispatch
            .observe_worker_pane(&self.authority, live_pid, current)
    }

    #[napi]
    pub fn settle(
        &mut self,
        mut ticket: ClassInstance<'_, OfficeHookDispatch>,
        success: bool,
        current_transport: bool,
        mut publication: Option<ClassInstance<'_, OfficeProviderLaunch>>,
        transport_pid: Option<f64>,
    ) -> OfficeHookSettlement {
        let publication = publication
            .as_deref_mut()
            .map(|launch| &mut launch.publication);
        ticket
            .dispatch
            .settle(
                &mut self.authority,
                success,
                current_transport,
                publication,
                transport_pid,
            )
            .into()
    }
}

fn placement_changed() -> Error {
    Error::from_reason("Original provider placement changed")
}

impl OfficeHookAuthority {
    fn start_path(
        &self,
        observed: OfficeHookStart,
        terminal: &OfficeSessionTerminal,
    ) -> napi::Result<LaunchPath> {
        self.placement
            .select_start(
                &self.authority,
                &terminal.terminal,
                observed.docker_launch,
                observed.worker_socket.as_deref(),
            )
            .ok_or_else(placement_changed)
    }

    fn stage_dispatch(
        &self,
        configuration: Configuration,
        path: LaunchPath,
        start: Option<&WorkspaceStart>,
    ) -> napi::Result<OfficeHookDispatch> {
        let generation = (configuration == Configuration::Prepared && path.exports_generation())
            .then(random_generation)
            .transpose()?;
        let mut dispatch = Dispatch::new(&self.authority, configuration, path, generation);
        if start.is_some_and(|start| !dispatch.bind_workspace_start(&self.authority, start)) {
            return Err(Error::from_reason("Session launch generation changed"));
        }
        Ok(OfficeHookDispatch { dispatch })
    }
}

#[napi]
impl OfficeHookDispatch {
    #[napi]
    pub fn bind_publication(
        &mut self,
        mut publication: ClassInstance<'_, OfficeProviderLaunch>,
    ) -> bool {
        publication.scope.matches_path(self.dispatch.path())
            && self.dispatch.bind_publication(&mut publication.publication)
    }

    #[napi(getter)]
    pub fn transport(&self) -> Option<String> {
        self.dispatch
            .path()
            .transport()
            .map(|transport| transport.label().to_owned())
    }

    #[napi(getter)]
    pub fn worker_pane_required(&self) -> bool {
        self.dispatch.path().needs_pane()
    }

    #[napi(getter)]
    pub fn generation(&self) -> Option<String> {
        self.dispatch.generation().map(str::to_owned)
    }

    #[napi(getter)]
    pub fn staged(&self) -> bool {
        self.dispatch.staged()
    }

    #[napi(getter)]
    pub fn dispatched(&self) -> bool {
        self.dispatch.dispatched()
    }

    #[napi]
    pub fn refuse(&mut self) {
        self.dispatch.refuse();
    }

    #[napi]
    pub fn attempted(&self, publication_fenced: bool, provider_only: bool) -> bool {
        self.dispatch.attempted(publication_fenced, provider_only)
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeProviderHookReport {
    pub live: bool,
    pub mode_capability: Option<String>,
    pub presented: Option<String>,
    pub reporting: bool,
    pub reachable: bool,
    pub event: String,
    pub source: Option<String>,
    pub sequence: Option<f64>,
}

#[napi]
impl OfficeHookAuthority {
    #[napi]
    pub fn accept_report(
        &mut self,
        input: OfficeProviderHookReport,
    ) -> Option<OfficeProviderHookEffects> {
        let report = Report {
            live: input.live,
            capability: capability(input.mode_capability.as_deref()),
            presented: input.presented.as_deref(),
            supervisor: Supervisor {
                reporting: input.reporting,
                reachable: input.reachable,
            },
            event: &input.event,
            source: input.source.as_deref(),
            sequence: input.sequence,
        };
        let effects = self
            .authority
            .accept_report(report, std::time::Instant::now())?;
        Some(OfficeProviderHookEffects {
            approval: OfficeHookApproval(effects.approval),
            answer_in_terminal: effects.answer_in_terminal,
            signal: effects.signal.map(|signal| signal.label().to_owned()),
            prompt: effects.prompt.map(|prompt| prompt.label().to_owned()),
            clears_prompt: effects.clears_prompt,
            compaction: effects.compaction.map(|report| report.label().to_owned()),
        })
    }
}

#[napi]
pub fn office_hooks_available(
    reporting: bool,
    reachable: bool,
    mode_capability: Option<String>,
    workspace: Option<String>,
) -> napi::Result<bool> {
    let configuration = workspace.as_deref().map(parse_configuration).transpose()?;
    Ok(capability(mode_capability.as_deref()).available(
        configuration,
        Supervisor {
            reporting,
            reachable,
        },
    ))
}

#[napi(object, object_from_js = false)]
pub struct OfficeProviderHookEffects {
    pub approval: OfficeHookApproval,
    pub answer_in_terminal: bool,
    pub signal: Option<String>,
    pub prompt: Option<String>,
    pub clears_prompt: bool,
    pub compaction: Option<String>,
}

#[napi]
pub fn office_provider_hook_display(payload: String) -> String {
    reverie_contracts::provider_hook_display::display_payload(&payload)
}

#[napi]
pub fn office_status_telemetry_report(payload: String) -> Option<String> {
    reverie_contracts::status_telemetry::normalize(&payload)
}

#[napi]
pub fn office_provider_callback_error(
    event: Option<String>,
    has_session: bool,
    valid_data: bool,
) -> Option<String> {
    reverie_contracts::office_hook::validate_callback(event.as_deref(), has_session, valid_data)
        .err()
        .map(str::to_owned)
}

fn capability(value: Option<&str>) -> Capability {
    match value {
        Some("always") => Capability::Always,
        Some("supervised") => Capability::Supervised,
        _ => Capability::None,
    }
}

fn configuration_name(configuration: Configuration) -> &'static str {
    match configuration {
        Configuration::Prepared => "prepared",
        Configuration::OptedOut => "opted-out",
        Configuration::Unknown => "unknown",
    }
}

fn parse_configuration(configuration: &str) -> napi::Result<Configuration> {
    match configuration {
        "prepared" => Ok(Configuration::Prepared),
        "opted-out" => Ok(Configuration::OptedOut),
        "unknown" => Ok(Configuration::Unknown),
        _ => Err(Error::from_reason("Unknown hook configuration")),
    }
}

fn admission_name(admission: Admission) -> &'static str {
    match admission {
        Admission::Refused => "refused",
        Admission::LegacyAttachment => "legacy-attachment",
        Admission::Preparing => "preparing",
        Admission::Current => "current",
        Admission::Supervised => "supervised",
    }
}

fn random_generation() -> napi::Result<Generation> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|_| Error::from_reason("Provider hook generation unavailable"))?;
    parse_generation(
        uuid::Builder::from_random_bytes(bytes)
            .into_uuid()
            .to_string(),
    )
}

fn parse_generation(value: String) -> napi::Result<Generation> {
    Generation::parse(value).ok_or_else(|| Error::from_reason("Invalid provider hook generation"))
}
