use super::pane_check::PaneCheck;
use super::{Authority, Configuration, Evidence, Generation, HookEpoch, WorkspaceStart};
use crate::live_sessions::Revision;
use crate::provider_launch::{Denial, HookReceipt, LaunchPath, Publication};
use std::sync::Arc;

enum Phase {
    Staged,
    Notifying { epoch: u64 },
    Authorized { epoch: u64, handoff: bool },
    Finished { epoch: u64, outcome: End },
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum End {
    Refused,
    Failed,
    Succeeded,
}

#[derive(Debug, Eq, PartialEq)]
pub enum DispatchError {
    Settled,
    Changed,
    Publication(Denial),
}

impl DispatchError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Settled => "Session launch dispatch was already settled",
            Self::Changed => "Session launch generation changed",
            Self::Publication(denial) => denial.message(),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Settlement {
    Rejected { fenced: bool },
    Confirmed,
    Published { initial: bool, local_mux: bool },
}

impl Settlement {
    pub fn succeeded(&self) -> bool {
        !matches!(self, Self::Rejected { .. })
    }

    pub fn fenced(&self) -> bool {
        matches!(self, Self::Rejected { fenced: true })
    }
}

/// Private launch ticket. An attachment can never commit another provider start.
pub struct Dispatch {
    binding: HookEpoch,
    original_provider: Revision,
    identity: Arc<()>,
    configuration: Configuration,
    generation: Option<Generation>,
    path: LaunchPath,
    publication_key: Option<Arc<HookReceipt>>,
    pane_check: PaneCheck,
    workspace_start: Option<Arc<super::workspace_start::WorkspaceSelection>>,
    phase: Phase,
}

impl Dispatch {
    pub fn new(
        authority: &Authority,
        configuration: Configuration,
        path: LaunchPath,
        generation: Option<Generation>,
    ) -> Self {
        Self {
            binding: authority.capture(),
            original_provider: authority.provider_revision(),
            identity: Arc::new(()),
            configuration,
            generation: generation
                .filter(|_| configuration == Configuration::Prepared && path.exports_generation()),
            publication_key: None,
            pane_check: PaneCheck::new(path.needs_pane()),
            path,
            workspace_start: None,
            phase: Phase::Staged,
        }
    }

    pub fn path(&self) -> &LaunchPath {
        &self.path
    }

    fn viewer_only(&self) -> bool {
        self.path == LaunchPath::Viewer
    }

    pub fn generation(&self) -> Option<&str> {
        self.generation.as_ref().map(Generation::as_str)
    }

    pub fn staged(&self) -> bool {
        matches!(self.phase, Phase::Staged)
    }

    pub fn dispatched(&self) -> bool {
        matches!(self.phase, Phase::Authorized { .. })
            && self
                .publication_key
                .as_ref()
                .map_or_else(|| self.viewer_only(), |receipt| receipt.issued())
    }

    pub(super) fn identity(&self) -> &Arc<()> {
        &self.identity
    }

    pub(super) fn belongs_to_start(&self, start: &WorkspaceStart) -> bool {
        self.workspace_start
            .as_ref()
            .is_some_and(|key| Arc::ptr_eq(key, start.key()))
    }

    pub(super) fn needs_pane_observation(&self) -> bool {
        self.dispatched() && self.pane_check.needs_observation()
    }

    pub(super) fn pane_observed(&self) -> bool {
        self.pane_check.confirmed()
    }

    pub(super) fn succeeded(&self) -> bool {
        matches!(
            self.phase,
            Phase::Finished {
                outcome: End::Succeeded,
                ..
            }
        )
    }

    pub fn current(&self, authority: &Authority) -> bool {
        let epoch = match self.phase {
            Phase::Staged => self.binding.epoch,
            Phase::Notifying { epoch }
            | Phase::Authorized { epoch, .. }
            | Phase::Finished { epoch, .. } => epoch,
        };
        self.binding.selected(authority)
            && epoch == authority.epoch
            && self
                .workspace_start
                .as_ref()
                .is_none_or(|key| authority.workspace_selection_current(key))
    }

    pub fn bind_workspace_start(&mut self, authority: &Authority, start: &WorkspaceStart) -> bool {
        if !self.staged()
            || !self.current(authority)
            || self.workspace_start.is_some()
            || !start.preparation_current(authority)
        {
            return false;
        }
        self.workspace_start = Some(Arc::clone(start.key()));
        true
    }

    pub fn refuse(&mut self) {
        if self.staged() {
            self.finish(self.binding.epoch, End::Refused, false);
        }
    }

    pub fn bind_publication(&mut self, publication: &mut Publication) -> bool {
        if self.viewer_only() || !self.staged() || self.publication_key.is_some() {
            return false;
        }
        self.publication_key =
            publication.bind_hook_dispatch(&self.binding.selection, &self.original_provider);
        self.publication_key.is_some()
    }

    /// Claim the original writer and revoke old hook evidence in one turn.
    /// Only the matching ticket may release the permit after notifications.
    pub fn begin(
        &mut self,
        authority: &mut Authority,
        publication: Option<&mut Publication>,
        acknowledged: bool,
    ) -> Result<bool, DispatchError> {
        if !self.staged() {
            return Err(DispatchError::Settled);
        }
        if !self.owns(authority) {
            return Err(DispatchError::Changed);
        }
        if !self.current(authority) {
            self.refuse();
            return Err(DispatchError::Changed);
        }
        let fenced = match (&self.publication_key, publication) {
            (Some(key), Some(launch)) if launch.owns_hook_dispatch(key) => {
                let launches = authority.subject.launches.clone();
                launch
                    .claim_hook_dispatch(key, acknowledged, &launches, || {
                        authority.fence();
                        authority.provider_revision()
                    })
                    .map_err(DispatchError::Publication)?;
                true
            }
            (None, None) if self.viewer_only() => false,
            _ => return Err(DispatchError::Changed),
        };
        self.phase = Phase::Notifying {
            epoch: authority.epoch,
        };
        Ok(fenced)
    }

    /// A listener can synchronously invalidate this dispatch. A rejected
    /// observation from the original transport closes its only permit.
    pub fn prepare(
        &mut self,
        authority: &mut Authority,
        mut publication: Option<&mut Publication>,
        current_transport: bool,
    ) -> bool {
        if !matches!(self.phase, Phase::Notifying { .. })
            || !self.owns(authority)
            || !self.matches_publication(publication.as_deref())
        {
            return false;
        }
        if !current_transport
            || !self.current(authority)
            || !self.authorize_execution(publication.as_deref_mut())
        {
            self.finish_publication(publication, false);
            self.finish(authority.epoch, End::Failed, false);
            return false;
        }
        if let Some(generation) = &self.generation {
            authority.publish(Evidence::Preparing(generation.clone()));
        }
        self.phase = Phase::Authorized {
            epoch: authority.epoch,
            handoff: false,
        };
        true
    }

    fn authorize_execution(&self, publication: Option<&mut Publication>) -> bool {
        match (&self.publication_key, publication) {
            (Some(key), Some(launch)) => launch.authorize_hook_dispatch(key),
            (None, None) => self.viewer_only(),
            _ => false,
        }
    }

    pub fn can_adopt(&self, authority: &Authority) -> bool {
        self.dispatched()
            && matches!(self.phase, Phase::Authorized { handoff: false, .. })
            && self.current(authority)
            && self.pane_check.allows_handoff()
    }

    pub fn adopt(&mut self, authority: &Authority) -> bool {
        if !self.can_adopt(authority) {
            return false;
        }
        self.phase = Phase::Authorized {
            epoch: authority.epoch,
            handoff: true,
        };
        true
    }

    /// Begin one observation after the original launch or respawn returned.
    pub fn begin_worker_pane_check(
        &mut self,
        authority: &Authority,
        pid: f64,
        returned_pid: Option<f64>,
    ) -> bool {
        self.dispatched() && self.current(authority) && self.pane_check.begin(pid, returned_pid)
    }

    pub fn observe_worker_pane(
        &mut self,
        authority: &Authority,
        live_pid: Option<f64>,
        current: bool,
    ) -> bool {
        self.dispatched() && self.current(authority) && self.pane_check.observe(live_pid, current)
    }

    pub fn attempted(&self, publication_fenced: bool, provider_only: bool) -> bool {
        let attempted = matches!(
            self.phase,
            Phase::Notifying { .. }
                | Phase::Authorized { .. }
                | Phase::Finished {
                    outcome: End::Failed | End::Succeeded,
                    ..
                }
        );
        (!provider_only || !self.viewer_only()) && (publication_fenced || attempted)
    }

    pub fn settle(
        &mut self,
        authority: &mut Authority,
        success: bool,
        current_transport: bool,
        publication: Option<&mut Publication>,
        transport_pid: Option<f64>,
    ) -> Settlement {
        if !self.owns(authority) || !self.matches_publication(publication.as_deref()) {
            return Settlement::Rejected { fenced: false };
        }
        let current_transport = current_transport && self.pane_check.confirms(transport_pid);
        if self.succeeded() && success {
            return if current_transport
                && self.current(authority)
                && publication.as_deref().is_none_or(Publication::returned)
            {
                Settlement::Confirmed
            } else {
                Settlement::Rejected { fenced: false }
            };
        }
        if matches!(
            self.phase,
            Phase::Finished {
                outcome: End::Refused | End::Failed,
                ..
            }
        ) {
            self.finish_publication(publication, false);
            return Settlement::Rejected { fenced: false };
        }
        let issued = self.execution_issued(publication.as_deref());
        // A provider reply is evidence of execution only. Its own publication
        // turn follows terminal delivery and any required pane observation.
        let publish = self
            .workspace_start
            .as_ref()
            .is_none_or(|start| start.may_publish(self));
        let result =
            self.settle_current(authority, success, current_transport && issued && publish);
        self.finish_publication(publication, result.succeeded());
        result
    }

    fn settle_current(
        &mut self,
        authority: &mut Authority,
        success: bool,
        current_transport: bool,
    ) -> Settlement {
        if self.staged() {
            if !success {
                return self.finish(authority.epoch, End::Refused, false);
            }
            return self.fail(authority, !self.viewer_only() && self.current(authority));
        }
        let current = self.current(authority);
        if !success || !current_transport || !current {
            return self.fail(authority, !self.viewer_only() && current);
        }
        if !self.viewer_only() {
            if self.workspace_start.is_some() && !authority.initial_launch.complete() {
                return self.fail(authority, true);
            }
            seal(authority, self.configuration, self.generation());
        }
        self.finish(authority.epoch, End::Succeeded, false)
    }

    /// A successful port response alone cannot prove a provider was issued.
    /// Callers first verify that this publication belongs to the ticket.
    pub(super) fn execution_issued(&self, publication: Option<&Publication>) -> bool {
        self.dispatched() && publication.is_none_or(Publication::claimed)
    }

    pub(super) fn matches_publication(&self, publication: Option<&Publication>) -> bool {
        match (&self.publication_key, publication) {
            (Some(key), Some(launch)) => launch.owns_hook_dispatch(key),
            (None, None) => self.viewer_only(),
            _ => false,
        }
    }

    fn finish_publication(&self, publication: Option<&mut Publication>, succeeded: bool) {
        if let (Some(launch), Some(key)) = (publication, &self.publication_key) {
            launch.settle_hook_dispatch(key, succeeded);
        }
    }

    fn fail(&mut self, authority: &mut Authority, fenced: bool) -> Settlement {
        if fenced {
            authority.fence();
        }
        self.finish(authority.epoch, End::Failed, fenced)
    }

    fn finish(&mut self, epoch: u64, outcome: End, fenced: bool) -> Settlement {
        self.phase = Phase::Finished { epoch, outcome };
        match outcome {
            End::Succeeded if self.viewer_only() => Settlement::Confirmed,
            End::Succeeded => Settlement::Published {
                initial: self.workspace_start.is_some(),
                local_mux: self.path == LaunchPath::LocalMux,
            },
            End::Failed | End::Refused => Settlement::Rejected { fenced },
        }
    }

    fn owns(&self, authority: &Authority) -> bool {
        Arc::ptr_eq(&self.binding.instance, &authority.instance)
    }
}

fn seal(authority: &mut Authority, configuration: Configuration, generation: Option<&str>) {
    let evidence = match (authority.evidence(), configuration) {
        (Evidence::Legacy, _) => Evidence::Legacy,
        (Evidence::Preparing(original), Configuration::Prepared)
            if generation == Some(original.as_str()) =>
        {
            Evidence::Prepared(original.clone())
        }
        (_, Configuration::OptedOut) => Evidence::OptedOut,
        _ => Evidence::Fenced,
    };
    authority.publish(evidence);
}
