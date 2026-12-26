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
    fn needs_offer(self) -> bool {
        matches!(
            self,
            Self::Register | Self::Prepare | Self::Listen | Self::Start
        )
    }
}

pub struct Rebuild(Sequence<Effect>);

impl Default for Rebuild {
    fn default() -> Self {
        Self(Sequence::new(REBUILD_EFFECTS.into()))
    }
}

impl Rebuild {
    pub fn reserve_driver(&mut self) -> Option<Driver<Effect>> {
        self.0.reserve_driver()
    }

    /// Admit only the driver turn this reservation expects on the Office thread.
    pub fn authorize(
        &mut self,
        turn: &Turn<Effect>,
        sessions: &LiveSessions,
        vacancy: &SessionVacancy,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        let current = self.may_advance(sessions, vacancy, owner_current, offer_current);
        self.0.authorize(turn, current)
    }

    /// Authorize work in flight after the reserved row has been registered.
    pub fn current(
        &self,
        sessions: &LiveSessions,
        vacancy: &SessionVacancy,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        let Some(next) = self.0.next() else {
            return false;
        };
        let launching = next.needs_offer() || next == Effect::RestoreHistory;
        sessions.vacancy_published(vacancy) && owner_current && (!launching || offer_current)
    }

    /// A call supplies the observation that the preceding effect returned.
    /// Starting the pane spends the offer. The original registration and
    /// current owner intent still fence every subsequent effect.
    fn may_advance(
        &self,
        sessions: &LiveSessions,
        vacancy: &SessionVacancy,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        let Some(effect) = self.0.next() else {
            return false;
        };
        let registered = match effect {
            Effect::Register => sessions.vacancy_current(vacancy),
            _ => sessions.vacancy_published(vacancy),
        };
        registered && owner_current && (!effect.needs_offer() || offer_current)
    }

    #[cfg(test)]
    fn next_effect(
        &mut self,
        sessions: &LiveSessions,
        vacancy: &SessionVacancy,
        owner_current: bool,
        offer_current: bool,
    ) -> Option<Effect> {
        let current = self.may_advance(sessions, vacancy, owner_current, offer_current);
        self.0.advance(current)
    }
}

#[cfg(test)]
mod tests;
