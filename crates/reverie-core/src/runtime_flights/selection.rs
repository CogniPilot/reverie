//! One registration owns the entire in-place CLI or custom model edit.
//! The paired console supplies observations and performs requested host effects.
use super::owner_restart::{
    OwnerRestartEffect, OwnerRestartFeedback, OwnerRestartOutcome, OwnerRestartStep,
    OwnerRestartTransition,
};
use std::{
    future::Future,
    sync::{
        Weak,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionKind {
    Mode,
    Model,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionEffect {
    InspectPane,
    AuditRequest,
    SelectMode,
    SetMux,
    ConfigureModel,
    RetireConfig,
    WarmModel,
    Restart(OwnerRestartEffect),
    AcceptMode,
    HoldMode,
    RestoreMode,
    RestoreMux,
    Persist,
    Project,
    Notify,
    Survivors,
    AuditSuccess,
    AuditFailure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionReply {
    Observed(OwnerRestartFeedback),
    Busy,
    Stale,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionOutcome {
    Started,
    Configured,
    Restored,
    Held,
    Stale,
    Busy,
    Failed(SelectionEffect),
}

/// A dropped registry entry invalidates even a driver retained by a caller.
/// Do not upgrade the weak reference across an application callback.
pub struct SelectionDriver {
    pub(super) registration: Weak<()>,
    pub(super) kind: SelectionKind,
    pub(super) started: AtomicBool,
}

impl SelectionDriver {
    pub async fn run<F, Fut, E>(&self, mut apply: F) -> Result<SelectionOutcome, E>
    where
        F: FnMut(SelectionEffect) -> Fut,
        Fut: Future<Output = Result<SelectionReply, E>>,
    {
        if self.started.swap(true, Ordering::AcqRel) {
            return Ok(SelectionOutcome::Stale);
        }
        let mut step = Step::edit(self.kind);
        while self.registration.strong_count() > 0 {
            let Some(effect) = step.effect() else {
                return Ok(step.finish());
            };
            let reply = apply(effect).await?;
            step = step.advance(reply);
        }
        Ok(SelectionOutcome::Stale)
    }
}

#[derive(Clone, Copy)]
enum Step {
    Edit(SelectionKind, &'static [SelectionEffect]),
    Restart(SelectionKind, OwnerRestartStep),
    Publish(SelectionOutcome, &'static [SelectionEffect]),
}

impl Step {
    fn edit(kind: SelectionKind) -> Self {
        use SelectionEffect::*;
        match kind {
            SelectionKind::Mode => {
                Self::Edit(kind, &[InspectPane, AuditRequest, SelectMode, SetMux])
            }
            SelectionKind::Model => Self::Edit(kind, &[ConfigureModel, RetireConfig, WarmModel]),
        }
    }

    fn effect(self) -> Option<SelectionEffect> {
        match self {
            Self::Restart(_, step) => Some(SelectionEffect::Restart(step.effect())),
            Self::Edit(_, effects) | Self::Publish(_, effects) => effects.first().copied(),
        }
    }

    fn finish(self) -> SelectionOutcome {
        match self {
            Self::Publish(outcome, []) => outcome,
            _ => SelectionOutcome::Stale,
        }
    }

    fn advance(self, reply: SelectionReply) -> Self {
        use SelectionOutcome::*;
        match reply {
            SelectionReply::Stale => Self::Publish(Stale, &[]),
            SelectionReply::Busy => Self::Publish(Busy, &[]),
            SelectionReply::Observed(feedback) => self.observed(feedback),
        }
    }

    fn observed(self, feedback: OwnerRestartFeedback) -> Self {
        use OwnerRestartFeedback::*;
        use SelectionEffect::*;
        match self {
            Self::Restart(kind, step) => match step.advance(feedback) {
                OwnerRestartTransition::Apply(next) => Self::Restart(kind, next),
                OwnerRestartTransition::Finished(result) => Self::settle(kind, step, result),
            },
            Self::Edit(SelectionKind::Mode, [SetMux]) if feedback == Refused => {
                // The target was selected in memory but the pane did not accept
                // it. Undo only that selection. No launch or mux rewrite.
                Self::Publish(SelectionOutcome::Stale, &[RestoreMode])
            }
            Self::Edit(kind, [_]) if feedback == Completed => {
                Self::Restart(kind, OwnerRestartStep::ClaimIntent)
            }
            Self::Edit(kind, [_, tail @ ..]) if feedback == Completed => Self::Edit(kind, tail),
            Self::Publish(outcome, [_, tail @ ..]) if feedback == Completed => {
                Self::Publish(outcome, tail)
            }
            Self::Edit(_, [effect, ..]) | Self::Publish(_, [effect, ..]) => {
                Self::Publish(SelectionOutcome::Failed(*effect), &[])
            }
            _ => Self::Publish(SelectionOutcome::Stale, &[]),
        }
    }

    fn settle(kind: SelectionKind, step: OwnerRestartStep, result: OwnerRestartOutcome) -> Self {
        use OwnerRestartOutcome::*;
        use SelectionEffect::*;
        match (kind, result) {
            (SelectionKind::Mode, Started) => Self::Publish(
                SelectionOutcome::Started,
                &[
                    AcceptMode,
                    Persist,
                    Project,
                    Notify,
                    Survivors,
                    AuditSuccess,
                ],
            ),
            (SelectionKind::Mode, Failed(_))
                if matches!(step, OwnerRestartStep::PreserveUnconfirmed(_)) =>
            {
                Self::Publish(
                    SelectionOutcome::Held,
                    &[HoldMode, Persist, Project, Notify],
                )
            }
            (SelectionKind::Mode, Refused | Failed(_)) => Self::Publish(
                SelectionOutcome::Restored,
                &[
                    RestoreMode,
                    RestoreMux,
                    Persist,
                    Project,
                    Notify,
                    AuditFailure,
                ],
            ),
            (SelectionKind::Model, Failed(effect)) => {
                Self::Publish(SelectionOutcome::Failed(Restart(effect)), &[])
            }
            (SelectionKind::Model, Started | Refused) => {
                let outcome = if result == Started {
                    SelectionOutcome::Started
                } else {
                    SelectionOutcome::Configured
                };
                Self::Publish(outcome, &[Persist, Project, Notify])
            }
        }
    }
}

#[cfg(test)]
mod tests;
