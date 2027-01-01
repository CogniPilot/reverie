//! The current provider launch is the authority for accepting harness reports.
mod dispatch;
mod effects;
mod initial_launch;
mod managed_poll;
mod pane_check;
mod publication;
mod workspace_preparation;
mod workspace_start;

use crate::{
    live_sessions::{Revision, SessionSelection, SessionSubject},
    session_waits::Signal,
};
pub use dispatch::{Dispatch, DispatchError, Settlement};
use effects::SupervisedSequence;
pub use effects::{Effects, Prompt, Report, Supervisor};
pub use managed_poll::{ManagedPollAdmission, ManagedPollLease};
pub use publication::{Approval, Publication, PublicationScope, StoppedPublication};
use std::sync::Arc;
use subtle::ConstantTimeEq;
pub use workspace_preparation::WorkspacePreparation;
pub use workspace_start::{
    WorkspaceCompletionEffect, WorkspaceLaunchEffect, WorkspaceStart, WorkspaceStartFailure,
    WorkspaceStartStep,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Capability {
    Always,
    Supervised,
    None,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Configuration {
    Prepared,
    OptedOut,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    Refused,
    LegacyAttachment,
    Preparing,
    Current,
    Supervised,
}

impl Admission {
    pub fn signal(self, event: &str, hooks_available: bool) -> Option<Signal> {
        if !hooks_available || !matches!(self, Self::Current | Self::Supervised) {
            return None;
        }
        match event {
            "stop" => Some(Signal::Stop),
            "permission_prompt" | "elicitation_dialog" => Some(Signal::Blocked),
            _ => None,
        }
    }
}

#[derive(Default)]
enum Evidence {
    #[default]
    Fenced,
    Legacy,
    OptedOut,
    Preparing(Generation),
    Prepared(Generation),
}

#[derive(Clone, Eq, PartialEq)]
pub struct Generation(Arc<str>);

impl Generation {
    pub fn parse(value: String) -> Option<Self> {
        ((1..=256).contains(&value.len())
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte)))
        .then(|| Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn matches(&self, presented: &str) -> bool {
        bool::from(self.as_str().as_bytes().ct_eq(presented.as_bytes()))
    }
}

struct HookEpoch {
    instance: Arc<()>,
    epoch: u64,
    selection: SessionSelection,
}

impl HookEpoch {
    fn current(&self, authority: &Authority) -> bool {
        self.epoch == authority.epoch && self.selected(authority)
    }

    fn selected(&self, authority: &Authority) -> bool {
        Arc::ptr_eq(&self.instance, &authority.instance) && self.selection.current()
    }

    fn same(&self, other: &Self) -> bool {
        self.epoch == other.epoch
            && Arc::ptr_eq(&self.instance, &other.instance)
            && self.selection.same(&other.selection)
    }
}

struct ReportEvidence {
    selection: SessionSelection,
    value: Evidence,
}

pub struct Authority {
    subject: SessionSubject,
    terminal: crate::session_terminal::startup::LaunchOwner,
    epoch: u64,
    stopped_publication: Option<u64>,
    evidence: ReportEvidence,
    instance: Arc<()>,
    active_start: Option<Arc<workspace_start::WorkspaceSelection>>,
    workspace_preparation: Option<WorkspacePreparation>,
    initial_launch: initial_launch::InitialLaunch,
    supervised: SupervisedSequence,
}

#[cfg(test)]
pub(crate) fn test_terminal() -> crate::session_terminal::SessionTerminal {
    use crate::session_terminal::{PanePlacement, SessionTerminal};
    SessionTerminal::new(PanePlacement::Local, false, false, false)
}

#[cfg(test)]
impl Default for Authority {
    fn default() -> Self {
        Self::new(&SessionSubject::fixture())
    }
}

impl Authority {
    #[cfg(test)]
    pub(crate) fn new(subject: &SessionSubject) -> Self {
        Self::for_terminal(subject, &test_terminal())
    }

    pub(crate) fn for_terminal(
        subject: &SessionSubject,
        terminal: &crate::session_terminal::SessionTerminal,
    ) -> Self {
        Self {
            subject: subject.clone(),
            terminal: crate::session_terminal::startup::LaunchOwner::new(terminal),
            epoch: 0,
            stopped_publication: None,
            evidence: ReportEvidence {
                selection: subject.select(),
                value: Evidence::Fenced,
            },
            instance: Arc::new(()),
            active_start: None,
            workspace_preparation: None,
            initial_launch: initial_launch::InitialLaunch::default(),
            supervised: SupervisedSequence::default(),
        }
    }

    pub(crate) fn owns_terminal(
        &self,
        terminal: &crate::session_terminal::SessionTerminal,
    ) -> bool {
        self.terminal.owns(terminal)
    }

    fn capture(&self) -> HookEpoch {
        HookEpoch {
            instance: Arc::clone(&self.instance),
            epoch: self.epoch,
            selection: self.subject.select(),
        }
    }

    fn evidence(&self) -> &Evidence {
        if self.evidence.selection.current() {
            &self.evidence.value
        } else {
            &Evidence::Fenced
        }
    }

    fn publish(&mut self, value: Evidence) {
        self.evidence = ReportEvidence {
            selection: self.subject.select(),
            value,
        };
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn configuration(&self) -> Configuration {
        match self.evidence() {
            Evidence::Prepared(_) => Configuration::Prepared,
            Evidence::OptedOut => Configuration::OptedOut,
            _ => Configuration::Unknown,
        }
    }

    pub fn generation(&self) -> Option<&str> {
        match self.evidence() {
            Evidence::Preparing(generation) | Evidence::Prepared(generation) => {
                Some(generation.as_str())
            }
            _ => None,
        }
    }

    pub fn restore_attachment(&mut self) {
        self.fence();
        self.publish(Evidence::Legacy);
    }

    pub fn attach_verified_worker(&mut self, generation: Option<Generation>) {
        self.fence();
        self.publish(generation.map_or(Evidence::OptedOut, Evidence::Prepared));
    }

    pub(crate) fn provider_revision(&self) -> Revision {
        self.subject.provider_revision()
    }

    pub(crate) fn fence_for_stop(&mut self) -> Revision {
        self.retain_workspace_preparation(None);
        self.fence();
        self.provider_revision()
    }

    pub fn fence(&mut self) {
        self.epoch = self
            .epoch
            .checked_add(1)
            .expect("provider hook epoch exhausted");
        self.subject.replace_provider();
        self.publish(Evidence::Fenced);
        self.stopped_publication = None;
    }

    pub fn admit(&self, live: bool, capability: Capability, presented: Option<&str>) -> Admission {
        if !live {
            return Admission::Refused;
        }
        match capability {
            Capability::None => Admission::Refused,
            Capability::Supervised => Admission::Supervised,
            Capability::Always => self.admit_configured(presented),
        }
    }

    fn admit_configured(&self, presented: Option<&str>) -> Admission {
        let matches =
            |generation: &Generation| presented.is_some_and(|raw| generation.matches(raw));
        match self.evidence() {
            Evidence::Legacy => Admission::LegacyAttachment,
            Evidence::Preparing(generation) if matches(generation) => Admission::Preparing,
            Evidence::Prepared(generation) if matches(generation) => Admission::Current,
            _ => Admission::Refused,
        }
    }

    pub fn permits_observation(&self, live: bool, capability: Capability) -> bool {
        live && (matches!(self.evidence(), Evidence::Legacy | Evidence::Prepared(_))
            || capability == Capability::Supervised)
    }
}
