use super::{Authority, Configuration, Evidence, Generation};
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
    initial_epoch: u64,
    configuration: Configuration,
    generation: Option<Generation>,
    viewer_only: bool,
    phase: Phase,
}

impl Dispatch {
    pub fn new(
        authority: &Authority,
        configuration: Configuration,
        viewer_only: bool,
        generation: Option<Generation>,
    ) -> Self {
        Self {
            instance: authority.instance.clone(),
            initial_epoch: authority.epoch,
            configuration,
            generation: generation
                .filter(|_| configuration == Configuration::Prepared && !viewer_only),
            viewer_only,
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

    pub fn current(&self, authority: &Authority) -> bool {
        let epoch = match self.phase {
            Phase::Staged => self.initial_epoch,
            Phase::Dispatched { epoch, .. } | Phase::Finished { epoch, .. } => epoch,
        };
        self.owns(authority) && epoch == authority.epoch
    }

    pub fn refuse(&mut self) {
        if self.staged() {
            self.finish(self.initial_epoch, End::Refused, false);
        }
    }

    pub fn begin(&mut self, authority: &mut Authority) -> Begin {
        if !self.staged() {
            return Begin::Settled;
        }
        if !self.current(authority) {
            self.refuse();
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
        matches!(self.phase, Phase::Dispatched { handoff: false, .. }) && self.current(authority)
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
    ) -> Settlement {
        if !self.owns(authority) {
            return Settlement {
                succeeded: false,
                fenced: false,
            };
        }
        if let Phase::Finished { outcome, .. } = self.phase {
            return Settlement {
                succeeded: outcome == End::Succeeded,
                fenced: false,
            };
        }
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
            seal(authority, self.configuration, self.generation());
        }
        self.finish(authority.epoch, End::Succeeded, false)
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
