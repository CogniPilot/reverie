//! Order the Office effects for one saved-session rebuild.
use crate::live_sessions::{
    LiveSessions, SessionVacancy,
    effects::{Driver, Sequence, Turn},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Register,
    Prepare,
    Listen,
    Start,
    RestoreHistory,
    Persist,
    InstallHooks,
    SeedPreamble,
    Announce,
    Complete,
}

const REBUILD_EFFECTS: &[Effect] = &[
    Effect::Register,
    Effect::Prepare,
    Effect::Listen,
    Effect::Start,
    Effect::RestoreHistory,
    Effect::Persist,
    Effect::InstallHooks,
    Effect::SeedPreamble,
    Effect::Announce,
    Effect::Complete,
];

impl Effect {
    /// History and persistence must still settle a completed launch when
    /// the workspace disappears. Hook installation writes to the directory.
    pub fn needs_workspace(self) -> bool {
        self.needs_offer() || matches!(self, Self::InstallHooks | Self::SeedPreamble)
    }

    fn needs_offer(self) -> bool {
        matches!(
            self,
            Self::Register | Self::Prepare | Self::Listen | Self::Start
        )
    }
}

/// A reservation always carries its own registration proof and launch receipts.
pub struct Rebuild {
    vacancy: SessionVacancy,
    sequence: Sequence<Effect>,
    progress: Progress,
}

enum Progress {
    Preparing,
    Starting(Turn<Effect>),
    Persisting(Turn<Effect>),
    Discarding,
    Settled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settlement {
    Restored,
    RetainHeld,
    Unconfirmed,
    Discard,
    Retry,
}

impl Progress {
    fn open(&self) -> bool {
        !matches!(self, Self::Discarding | Self::Settled)
    }

    fn may_advance(&self) -> bool {
        match self {
            Self::Preparing => true,
            Self::Starting(turn) | Self::Persisting(turn) => turn.reply() == Some(true),
            Self::Discarding | Self::Settled => false,
        }
    }
}

impl Rebuild {
    pub fn new(vacancy: SessionVacancy) -> Self {
        Self {
            vacancy,
            sequence: Sequence::new(REBUILD_EFFECTS.into()),
            progress: Progress::Preparing,
        }
    }

    pub fn vacancy(&self) -> &SessionVacancy {
        &self.vacancy
    }

    pub fn reserve_driver(&mut self) -> Option<Driver<Effect>> {
        self.progress.open().then_some(())?;
        self.sequence.reserve_driver()
    }

    /// Keep the actual authorized turns. The next stage cannot supply an
    /// acknowledgement for a different driver or for an earlier registration.
    pub fn authorize(
        &mut self,
        turn: &Turn<Effect>,
        sessions: &LiveSessions,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        let current =
            self.progress.may_advance() && self.may_advance(sessions, owner_current, offer_current);
        if !self.sequence.authorize(turn, current) {
            return false;
        }
        match turn.effect() {
            Effect::Start => self.progress = Progress::Starting(turn.clone()),
            Effect::Persist => self.progress = Progress::Persisting(turn.clone()),
            _ => {}
        }
        true
    }

    /// Authorize work in flight after the reserved row has been registered.
    pub fn current(
        &self,
        sessions: &LiveSessions,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        let Some(next) = self.sequence.next() else {
            return false;
        };
        let launching = next.needs_offer() || next == Effect::RestoreHistory;
        self.progress.open()
            && sessions.vacancy_published(&self.vacancy)
            && owner_current
            && (!launching || offer_current)
    }

    fn may_advance(
        &self,
        sessions: &LiveSessions,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        let Some(effect) = self.sequence.next() else {
            return false;
        };
        let registered = match effect {
            Effect::Register => sessions.vacancy_current(&self.vacancy),
            _ => sessions.vacancy_published(&self.vacancy),
        };
        registered && owner_current && (!effect.needs_offer() || offer_current)
    }

    /// A missing launch reply cannot prove refusal. Once launch succeeded,
    /// failure to restore history or save it must never replay the launch.
    /// Optional notices after persistence cannot turn a restore into a rollback.
    pub fn settle(
        &mut self,
        sessions: &LiveSessions,
        owner_current: Option<bool>,
        provider_held: bool,
    ) -> Option<Settlement> {
        if !self.progress.open() {
            return None;
        }
        let original = sessions.vacancy_published(&self.vacancy);
        let result = if provider_held {
            if original {
                Settlement::RetainHeld
            } else {
                Settlement::Unconfirmed
            }
        } else {
            self.outcome(original, owner_current)
        };
        self.progress = match result {
            Settlement::Discard => Progress::Discarding,
            _ => Progress::Settled,
        };
        Some(result)
    }

    fn outcome(&self, original: bool, owner_current: Option<bool>) -> Settlement {
        let saved = match &self.progress {
            Progress::Preparing => return before_launch(original),
            Progress::Starting(turn) => match turn.reply() {
                None => return Settlement::Unconfirmed,
                Some(false) => return before_launch(original),
                Some(true) => false,
            },
            Progress::Persisting(turn) => turn.reply() == Some(true),
            Progress::Discarding | Progress::Settled => return Settlement::Unconfirmed,
        };
        match (original, owner_current, saved) {
            (true, Some(false), _) => Settlement::Discard,
            (true, Some(true), true) => Settlement::Restored,
            _ => Settlement::Unconfirmed,
        }
    }

    pub fn finish_discard(
        &mut self,
        sessions: &LiveSessions,
        confirmed: bool,
    ) -> Option<Settlement> {
        if !matches!(self.progress, Progress::Discarding) {
            return None;
        }
        self.progress = Progress::Settled;
        Some(if confirmed && sessions.discard_confirmed(&self.vacancy) {
            Settlement::Retry
        } else {
            Settlement::Unconfirmed
        })
    }
}

fn before_launch(original: bool) -> Settlement {
    if original {
        Settlement::Discard
    } else {
        Settlement::Retry
    }
}

#[cfg(test)]
mod tests;
