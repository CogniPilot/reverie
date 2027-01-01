//! Exclusive workspace startup and the custody of its asynchronous callbacks.

use super::{Authority, Configuration, Dispatch};
use crate::session_terminal::TerminalBinding;
use crate::{
    live_sessions::{
        SessionSelection,
        effects::{Driver, Sequence, Turn},
    },
    provider_launch::{
        Publication,
        preparation::{PreparationEffect, ProviderPreparation},
    },
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

mod launch;
pub use launch::WorkspaceLaunchEffect;

// A dispatch may already exist when the output subscription arrives.
// Both the ticket and the caller must see the same one-way result.
pub(super) struct WorkspaceSelection {
    subject: SessionSelection,
    delivery: OnceLock<Delivery>,
    completion: Mutex<Completion>,
}

enum Delivery {
    Installed(TerminalBinding),
    Refused,
}

impl WorkspaceSelection {
    fn completion(&self) -> MutexGuard<'_, Completion> {
        self.completion
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn may_publish(&self, ticket: &Dispatch) -> bool {
        matches!(&*self.completion(), Completion::Publishing(id) if Arc::ptr_eq(id, ticket.identity()))
    }

    fn current(&self) -> bool {
        self.subject.current()
            && match self.delivery.get() {
                None => true,
                Some(Delivery::Installed(binding)) => binding.current(),
                Some(Delivery::Refused) => false,
            }
    }
}

/// One shell or interactive startup on the original hook authority.
pub struct WorkspaceStart {
    authority: Arc<()>,
    key: Arc<WorkspaceSelection>,
    epoch: u64,
    retired: bool,
    completion_effects: Option<Sequence<WorkspaceCompletionEffect>>,
    preparation: Option<ProviderPreparation>,
    configuration: Option<Configuration>,
    launch: Option<launch::WorkspaceLaunch>,
}

enum Completion {
    Launching,
    Observing(Arc<()>),
    Ready(Arc<()>),
    Publishing(Arc<()>),
    Finished,
}

impl Completion {
    fn owns(&self, ticket: &Dispatch) -> bool {
        match self {
            Self::Observing(identity) | Self::Ready(identity) | Self::Publishing(identity) => {
                Arc::ptr_eq(identity, ticket.identity())
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceStartStep {
    Complete,
    ObservePane,
    Publish,
    Stopped,
    Changed,
    ProviderUnconfirmed,
    AttachmentUnconfirmed,
}

#[derive(Clone, Copy)]
pub enum WorkspaceCompletionEffect {
    ObservePane,
    Publish,
    Complete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceStartFailure {
    Stopped,
    ProviderUnconfirmed,
    Refused,
}

impl WorkspaceStart {
    pub fn retired(&self) -> bool {
        self.retired
    }

    pub(super) fn key(&self) -> &Arc<WorkspaceSelection> {
        &self.key
    }

    fn may_prepare(&self, authority: &Authority) -> bool {
        matches!(*self.key.completion(), Completion::Launching)
            && self.epoch == authority.epoch
            && authority.workspace_selection_current(self.key())
    }

    pub(super) fn preparation_current(&self, authority: &Authority) -> bool {
        self.may_prepare(authority)
            && self
                .preparation
                .as_ref()
                .is_none_or(ProviderPreparation::completed)
    }
}

impl Authority {
    pub fn begin_workspace_start(&mut self, prepare_provider: bool) -> Option<WorkspaceStart> {
        if self.active_start.is_some() {
            return None;
        }
        let key = Arc::new(WorkspaceSelection {
            subject: self.subject.select(),
            delivery: OnceLock::new(),
            completion: Mutex::new(Completion::Launching),
        });
        self.active_start = Some(Arc::clone(&key));
        Some(WorkspaceStart {
            authority: Arc::clone(&self.instance),
            key,
            epoch: self.epoch,
            retired: false,
            completion_effects: None,
            preparation: prepare_provider.then(ProviderPreparation::default),
            configuration: None,
            launch: None,
        })
    }

    pub fn configure_workspace_start(
        &self,
        start: &mut WorkspaceStart,
        configuration: Configuration,
    ) -> bool {
        if !self.can_configure_workspace_start(start) {
            return false;
        }
        start.configuration = Some(configuration);
        true
    }

    /// The original local start consumes its settings receipt inside the same configuration decision.
    pub fn configure_prepared_workspace_start(
        &mut self,
        start: &mut WorkspaceStart,
        workspace: &[u16],
    ) -> bool {
        if !self.can_configure_workspace_start(start) {
            return false;
        }
        let configuration = self
            .take_workspace_preparation()
            .map_or(Configuration::Unknown, |receipt| receipt.consume(workspace));
        start.configuration = Some(configuration);
        true
    }

    fn can_configure_workspace_start(&self, start: &WorkspaceStart) -> bool {
        start.may_prepare(self) && start.configuration.is_none()
    }

    pub fn workspace_start_configuration(&self, start: &WorkspaceStart) -> Option<Configuration> {
        self.workspace_selection_current(start.key())
            .then_some(start.configuration)
            .flatten()
    }

    pub fn reserve_workspace_preparation(
        &self,
        start: &mut WorkspaceStart,
    ) -> Option<Driver<PreparationEffect>> {
        if !start.may_prepare(self) || !start.launch.as_ref()?.preparing() {
            return None;
        }
        start.preparation.as_mut()?.reserve()
    }

    pub fn authorize_workspace_preparation(
        &self,
        start: &mut WorkspaceStart,
        turn: &Turn<PreparationEffect>,
        terminal: &crate::session_terminal::SessionTerminal,
        admitted: bool,
    ) -> bool {
        let current = admitted
            && start.may_prepare(self)
            && start
                .launch
                .as_ref()
                .is_some_and(|launch| launch.preparing() && launch.transport_current(terminal));
        start
            .preparation
            .as_mut()
            .is_some_and(|preparation| preparation.authorize(turn, current))
    }

    pub fn workspace_start_current(&self, start: &WorkspaceStart, preparing: bool) -> bool {
        self.workspace_selection_current(start.key()) && (!preparing || start.epoch == self.epoch)
    }

    pub(super) fn workspace_selection_current(&self, key: &Arc<WorkspaceSelection>) -> bool {
        key.current() && self.owns_workspace_start(key)
    }

    // Revocation blocks effects, never the original attempt's abort or release.
    fn owns_workspace_start(&self, key: &Arc<WorkspaceSelection>) -> bool {
        self.active_start
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, key))
    }

    pub fn reserve_workspace_completion(
        &self,
        start: &mut WorkspaceStart,
        ticket: Option<&Dispatch>,
        publication: Option<&Publication>,
    ) -> (
        WorkspaceStartStep,
        Option<Driver<WorkspaceCompletionEffect>>,
    ) {
        use WorkspaceCompletionEffect::{Complete, ObservePane, Publish};
        let step = self.begin_workspace_completion(start, ticket, publication);
        let effects: &[_] = match step {
            WorkspaceStartStep::ObservePane => &[ObservePane, Publish, Complete],
            WorkspaceStartStep::Publish => &[Publish, Complete],
            _ => return (step, None),
        };
        let mut sequence = Sequence::new(Arc::from(effects));
        let driver = sequence.reserve_driver();
        start.completion_effects = Some(sequence);
        (step, driver)
    }

    pub fn authorize_workspace_completion(
        &self,
        start: &mut WorkspaceStart,
        ticket: &Dispatch,
        publication: Option<&Publication>,
        turn: &Turn<WorkspaceCompletionEffect>,
    ) -> WorkspaceStartStep {
        if start.retired() {
            return WorkspaceStartStep::Stopped;
        }
        if !start.key.completion().owns(ticket) || !ticket.matches_publication(publication) {
            return WorkspaceStartStep::Changed;
        }
        let effect = turn.effect();
        let current = self.workspace_completion_effect_current(start, ticket, effect);
        if !start
            .completion_effects
            .as_mut()
            .is_some_and(|sequence| sequence.authorize(turn, current))
        {
            return WorkspaceStartStep::Changed;
        }
        match effect {
            WorkspaceCompletionEffect::ObservePane => WorkspaceStartStep::ObservePane,
            WorkspaceCompletionEffect::Publish => {
                *start.key.completion() = Completion::Publishing(Arc::clone(ticket.identity()));
                WorkspaceStartStep::Publish
            }
            WorkspaceCompletionEffect::Complete => {
                self.settle_workspace_completion(start, ticket, publication)
            }
        }
    }

    fn workspace_completion_effect_current(
        &self,
        start: &WorkspaceStart,
        ticket: &Dispatch,
        effect: WorkspaceCompletionEffect,
    ) -> bool {
        use WorkspaceCompletionEffect::{Complete, ObservePane, Publish};
        match (effect, &*start.key.completion()) {
            (Complete, Completion::Publishing(_)) => return true,
            (ObservePane, Completion::Observing(_)) | (Publish, Completion::Ready(_)) => {}
            (Publish, Completion::Observing(_)) if ticket.pane_observed() => {}
            _ => return false,
        }
        self.workspace_start_current(start, false) && ticket.current(self)
    }

    fn begin_workspace_completion(
        &self,
        start: &mut WorkspaceStart,
        ticket: Option<&Dispatch>,
        publication: Option<&Publication>,
    ) -> WorkspaceStartStep {
        if start.retired() {
            return WorkspaceStartStep::Stopped;
        }
        if !matches!(*start.key.completion(), Completion::Launching)
            || start.key.delivery.get().is_none()
            || !self.workspace_start_current(start, false)
        {
            return WorkspaceStartStep::Changed;
        }
        // The retained-pane restart already published its provider. It advances
        // the hook epoch and must never publish a second workspace dispatch.
        let restarted = start
            .launch
            .as_ref()
            .is_some_and(launch::WorkspaceLaunch::retained_pane);
        if restarted && ticket.is_some() {
            return WorkspaceStartStep::Changed;
        }
        let Some(ticket) = ticket else {
            if publication.is_some() || (!restarted && !start.preparation_current(self)) {
                return WorkspaceStartStep::Changed;
            }
            *start.key.completion() = Completion::Finished;
            return WorkspaceStartStep::Complete;
        };
        if !ticket.belongs_to_start(start)
            || !ticket.matches_publication(publication)
            || !ticket.current(self)
        {
            return WorkspaceStartStep::Changed;
        }
        if !ticket.execution_issued(publication) {
            *start.key.completion() = Completion::Finished;
            return Self::unconfirmed(ticket, publication);
        }
        let identity = Arc::clone(ticket.identity());
        if ticket.needs_pane_observation() {
            *start.key.completion() = Completion::Observing(identity);
            WorkspaceStartStep::ObservePane
        } else {
            *start.key.completion() = Completion::Ready(identity);
            WorkspaceStartStep::Publish
        }
    }

    fn settle_workspace_completion(
        &self,
        start: &mut WorkspaceStart,
        ticket: &Dispatch,
        publication: Option<&Publication>,
    ) -> WorkspaceStartStep {
        *start.key.completion() = Completion::Finished;
        if self.workspace_start_current(start, false)
            && ticket.current(self)
            && ticket.succeeded()
            && publication.is_none_or(Publication::returned)
        {
            return WorkspaceStartStep::Complete;
        }
        Self::unconfirmed(ticket, publication)
    }

    fn unconfirmed(ticket: &Dispatch, publication: Option<&Publication>) -> WorkspaceStartStep {
        if ticket.attempted(publication.is_some_and(Publication::fenced), true) {
            WorkspaceStartStep::ProviderUnconfirmed
        } else {
            WorkspaceStartStep::AttachmentUnconfirmed
        }
    }

    pub fn abort_workspace_completion(
        &self,
        start: &mut WorkspaceStart,
        ticket: Option<&Dispatch>,
        publication: Option<&Publication>,
    ) -> WorkspaceStartFailure {
        if start.retired() || !self.owns_workspace_start(start.key()) {
            return WorkspaceStartFailure::Stopped;
        }
        *start.key.completion() = Completion::Finished;
        if ticket.is_some_and(|ticket| {
            ticket.belongs_to_start(start)
                && ticket.matches_publication(publication)
                && ticket.attempted(publication.is_some_and(Publication::fenced), true)
        }) {
            WorkspaceStartFailure::ProviderUnconfirmed
        } else {
            WorkspaceStartFailure::Refused
        }
    }

    pub fn finish_workspace_start(&mut self, start: &WorkspaceStart) -> bool {
        if !self.owns_workspace_start(start.key()) {
            return false;
        }
        self.active_start = None;
        true
    }

    /// Stopped recovery can follow its original start after that start returns.
    /// It cannot finish a replacement start created after the captured snapshot.
    pub fn workspace_start_retirement_current(&self, start: Option<&WorkspaceStart>) -> bool {
        match start {
            Some(start) => {
                start.key.subject.current()
                    && Arc::ptr_eq(&self.instance, &start.authority)
                    && (self.active_start.is_none() || self.owns_workspace_start(start.key()))
            }
            None => self.active_start.is_none(),
        }
    }

    pub fn retire_workspace_start(&mut self, start: &mut WorkspaceStart) -> bool {
        if !self.workspace_start_retirement_current(Some(start)) {
            return false;
        }
        start.retired = true;
        self.active_start = None;
        true
    }
}
