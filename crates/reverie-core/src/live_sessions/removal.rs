//! Order session removal around its original stop and publication.
use super::{
    effects::{Driver, Sequence, Turn},
    files::FileStep,
};
use crate::subagent_sources::{SessionRoster, SubagentSources};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalEffect {
    PrepareCleanup,
    ClearRunningIntent,
    RemoveWithLayout,
    AnnounceRemoval,
    StopGuarded,
    StopSubagents,
    StopSession,
    DetachObservers,
    RemoveSessionFiles,
    Retire,
    RemoveSlot,
    SaveSnapshot,
    ResolveWaits,
    Complete,
}

/// Orders the entire claimed cleanup around the application's transport and layout effects.
pub(super) struct CleanupLifecycle(Sequence<RemovalEffect>);

impl CleanupLifecycle {
    pub(super) fn new(killing: bool) -> Self {
        use RemovalEffect::*;
        let effects: &[RemovalEffect] = if killing {
            &[
                PrepareCleanup,
                ClearRunningIntent,
                RemoveWithLayout,
                AnnounceRemoval,
            ]
        } else {
            &[PrepareCleanup, RemoveWithLayout, AnnounceRemoval]
        };
        Self(Sequence::new(effects.into()))
    }

    pub(super) fn reserve_driver(&mut self) -> Option<Driver<RemovalEffect>> {
        self.0.reserve_driver()
    }

    pub(super) fn authorize(&mut self, turn: &Turn<RemovalEffect>, published: bool) -> bool {
        let needs_publication = match self.0.next() {
            Some(RemovalEffect::AnnounceRemoval) => true,
            Some(_) => false,
            None => return false,
        };
        self.0.authorize(turn, needs_publication == published)
    }

    pub(super) fn removal_admitted(&self) -> bool {
        self.0.next() == Some(RemovalEffect::AnnounceRemoval)
    }
}

pub(super) struct Removal {
    effects: Sequence<RemovalEffect>,
    current: Option<RemovalEffect>,
    roster: Option<SessionRoster>,
    files: FileStep,
}

impl Removal {
    pub(super) fn new(live: bool, killing: bool, guarded: bool) -> Self {
        use RemovalEffect::*;
        let mut effects = Vec::new();
        if guarded {
            effects.push(StopGuarded);
        }
        if live && !guarded {
            if killing {
                effects.push(StopSubagents);
            }
            effects.push(StopSession);
        }
        effects.push(DetachObservers);
        if live && killing {
            if !guarded {
                effects.push(RemoveSessionFiles);
            }
            effects.push(Retire);
        } else {
            effects.push(RemoveSlot);
        }
        effects.extend([ResolveWaits, Complete]);
        Self::from_effects(effects)
    }

    pub(super) fn partial(saved: bool) -> Self {
        use RemovalEffect::*;
        let publication = if saved { SaveSnapshot } else { RemoveSlot };
        Self::from_effects(vec![StopGuarded, publication, Complete])
    }

    fn from_effects(effects: Vec<RemovalEffect>) -> Self {
        Self {
            effects: Sequence::new(effects.into()),
            current: None,
            roster: None,
            files: FileStep::Pending,
        }
    }

    pub(super) fn reserve_driver(&mut self) -> Option<Driver<RemovalEffect>> {
        self.effects.reserve_driver()
    }

    pub(super) fn authorize(
        &mut self,
        turn: &Turn<RemovalEffect>,
        published: bool,
        session: &[u16],
        sources: Option<&SubagentSources>,
    ) -> bool {
        use RemovalEffect::*;
        let Some(effect) = self.effects.next() else {
            return false;
        };
        let needs_publication = matches!(effect, ResolveWaits | Complete);
        let ready = match effect {
            StopSubagents => sources.is_some(),
            ResolveWaits | Complete => true,
            _ => self
                .roster
                .as_ref()
                .is_none_or(|bound| sources.is_some_and(|current| bound.empty_in(current))),
        };
        if self
            .effects
            .authorize(turn, ready && needs_publication == published)
        {
            if effect == StopSubagents {
                self.roster = sources.map(|current| current.roster(session));
            }
            self.current = Some(effect);
            return true;
        }
        if self.effects.next().is_none() {
            self.current = None;
        }
        false
    }

    pub(super) fn file_step(&mut self) -> Option<&mut FileStep> {
        (self.current == Some(RemovalEffect::RemoveSessionFiles)).then_some(&mut self.files)
    }

    pub(super) fn uploads_released(&self) -> bool {
        matches!(
            self.files,
            FileStep::Retired {
                uploads_released: true
            }
        )
    }

    pub(super) fn allows_publication(&self, publication: RemovalEffect) -> bool {
        self.current == Some(publication)
    }
}
