use super::pane_check::PaneCheck;
use super::{Authority, Configuration, Evidence, Generation, InitialLaunchSubject, WorkspaceStart};
use crate::provider_launch::Publication;
use std::sync::Arc;

enum Phase {
    Staged,
    Dispatched { epoch: u64, handoff: bool },
    Finished { epoch: u64, outcome: End },
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum End {
    Refused,
    Failed,
    Succeeded,
}

pub enum Begin {
    Dispatched { fenced: bool },
    Settled,
    Changed,
}

pub struct Settlement {
    pub succeeded: bool,
    pub fenced: bool,
}

/// Private launch ticket. An attachment can never commit another provider start.
pub struct Dispatch {
    instance: Arc<()>,
    identity: Arc<()>,
    initial_epoch: u64,
    configuration: Configuration,
    generation: Option<Generation>,
    viewer_only: bool,
    publication_key: Option<Arc<()>>,
    pane_check: PaneCheck,
    workspace_start: Option<Arc<crate::live_sessions::SessionSelection>>,
    phase: Phase,
}

impl Dispatch {
    pub fn new(
        authority: &Authority,
        configuration: Configuration,
        viewer_only: bool,
        generation: Option<Generation>,
        worker_pane_required: bool,
    ) -> Self {
        Self {
            instance: authority.instance.clone(),
            identity: Arc::new(()),
            initial_epoch: authority.epoch,
            configuration,
            generation: generation
                .filter(|_| configuration == Configuration::Prepared && !viewer_only),
            viewer_only,
            publication_key: None,
            pane_check: PaneCheck::new(worker_pane_required && !viewer_only),
            workspace_start: None,
            phase: Phase::Staged,
        }
    }

    pub fn generation(&self) -> Option<&str> {
        self.generation.as_ref().map(Generation::as_str)
    }

    pub fn staged(&self) -> bool {
        matches!(self.phase, Phase::Staged)
    }

    pub fn dispatched(&self) -> bool {
        matches!(self.phase, Phase::Dispatched { .. })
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
            Phase::Staged => self.initial_epoch,
            Phase::Dispatched { epoch, .. } | Phase::Finished { epoch, .. } => epoch,
        };
        self.owns(authority)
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
            self.finish(self.initial_epoch, End::Refused, false);
        }
    }

    pub fn bind_publication(&mut self, publication: &mut Publication) -> bool {
        if self.viewer_only || !self.staged() || self.publication_key.is_some() {
            return false;
        }
        self.publication_key = publication.bind_hook_dispatch();
        self.publication_key.is_some()
    }

    pub fn begin(&mut self, authority: &mut Authority, publication: Option<&Publication>) -> Begin {
        if !self.staged() {
            return Begin::Settled;
        }
        if !self.current(authority) {
            self.refuse();
            return Begin::Changed;
        }
        if !self.matches_publication(publication)
            || publication.is_some_and(|launch| !launch.claimed())
        {
            return Begin::Changed;
        }
        let fenced = !self.viewer_only;
        if fenced {
            authority.fence();
        }
        self.phase = Phase::Dispatched {
            epoch: authority.epoch,
            handoff: false,
        };
        Begin::Dispatched { fenced }
    }

    /// Run after the caller has delivered the fence notification and rechecked
    /// its live session and transport. A listener can invalidate the dispatch.
    pub fn prepare(&self, authority: &mut Authority) -> bool {
        if !matches!(self.phase, Phase::Dispatched { .. }) || !self.current(authority) {
            return false;
        }
        if let Some(generation) = &self.generation {
            authority.evidence = Evidence::Preparing(generation.clone());
        }
        true
    }

    pub fn can_adopt(&self, authority: &Authority) -> bool {
        matches!(self.phase, Phase::Dispatched { handoff: false, .. })
            && self.current(authority)
            && self.pane_check.allows_handoff()
    }

    pub fn adopt(&mut self, authority: &Authority) -> bool {
        if !self.can_adopt(authority) {
            return false;
        }
        self.phase = Phase::Dispatched {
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
            Phase::Dispatched { .. }
                | Phase::Finished {
                    outcome: End::Failed | End::Succeeded,
                    ..
                }
        );
        (!provider_only || !self.viewer_only) && (publication_fenced || attempted)
    }

    pub fn settle(
        &mut self,
        authority: &mut Authority,
        success: bool,
        current_transport: bool,
        publication: Option<&mut Publication>,
        transport_pid: Option<f64>,
        initial_subject: Option<InitialLaunchSubject<'_>>,
    ) -> Settlement {
        if !self.owns(authority) || !self.matches_publication(publication.as_deref()) {
            return Settlement {
                succeeded: false,
                fenced: false,
            };
        }
        let current_transport = current_transport && self.pane_check.confirms(transport_pid);
        if let Phase::Finished { outcome, .. } = self.phase {
            if outcome == End::Succeeded && success {
                return Settlement {
                    succeeded: current_transport
                        && self.current(authority)
                        && publication.as_ref().is_none_or(|launch| launch.returned()),
                    fenced: false,
                };
            }
            if outcome != End::Succeeded {
                self.finish_publication(publication, false);
                return Settlement {
                    succeeded: false,
                    fenced: false,
                };
            }
        }
        let claimed = publication.as_ref().is_none_or(|launch| launch.claimed());
        let result = self.settle_current(
            authority,
            success,
            current_transport && claimed,
            initial_subject,
        );
        self.finish_publication(publication, result.succeeded);
        result
    }

    fn settle_current(
        &mut self,
        authority: &mut Authority,
        success: bool,
        current_transport: bool,
        initial_subject: Option<InitialLaunchSubject<'_>>,
    ) -> Settlement {
        if self.staged() {
            if !success {
                return self.finish(authority.epoch, End::Refused, false);
            }
            return self.fail(authority, self.current(authority));
        }
        let current = self.current(authority);
        if !success || !current_transport || !current {
            return self.fail(authority, !self.viewer_only && current);
        }
        if !self.viewer_only {
            if self.workspace_start.is_some() && !authority.initial_launch.complete(initial_subject)
            {
                return self.fail(authority, true);
            }
            seal(authority, self.configuration, self.generation());
        }
        self.finish(authority.epoch, End::Succeeded, false)
    }

    pub(super) fn matches_publication(&self, publication: Option<&Publication>) -> bool {
        match (&self.publication_key, publication) {
            (Some(key), Some(launch)) => launch.owns_hook_dispatch(key),
            (None, None) => self.viewer_only,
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
        Settlement {
            succeeded: outcome == End::Succeeded,
            fenced,
        }
    }

    fn owns(&self, authority: &Authority) -> bool {
        Arc::ptr_eq(&self.instance, &authority.instance)
    }
}

fn seal(authority: &mut Authority, configuration: Configuration, generation: Option<&str>) {
    authority.evidence = match (&authority.evidence, configuration) {
        (Evidence::Legacy, _) => Evidence::Legacy,
        (Evidence::Preparing(original), Configuration::Prepared)
            if generation == Some(original.as_str()) =>
        {
            Evidence::Prepared(original.clone())
        }
        (_, Configuration::OptedOut) => Evidence::OptedOut,
        _ => Evidence::Fenced,
    };
}
