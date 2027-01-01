//! One boot census, reserved before the optional reboot offer can yield.
//! A refused row leaves its neighbours available but cannot unlock pruning.
use super::{
    Id, LiveSessions, PaneAdoption, SessionRegistration, SessionVacancy,
    effects::{Driver, Sequence, Turn},
};
use std::sync::Arc;
mod hooks;
pub use hooks::RecoveredWorkspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Offer,
    Restore(u32),
    Hooks,
    Statistics,
    Watch,
    Complete,
}

pub enum Plan {
    Excluded,
    Disputed,
    Restore { saved: bool },
}

enum Entry {
    Existing(SessionRegistration),
    Excluded(SessionVacancy),
    Restore(PaneAdoption),
    Held,
}

pub struct Recovery {
    origin: Arc<()>,
    rows: Vec<Entry>,
    effects: Sequence<Effect>,
    pending: Option<Turn<Effect>>,
    hooks_taken: bool,
    closed: bool,
}

impl Recovery {
    pub fn begin(
        sessions: &mut LiveSessions,
        survivors: &[Id],
        registry: &[Id],
        plan: impl Fn(usize) -> Plan,
    ) -> Option<Self> {
        let selected = PaneAdoption::select(sessions, survivors, registry)?;
        let mut effects = vec![Effect::Offer];
        let mut rows = Vec::with_capacity(registry.len());
        for (index, id) in registry.iter().enumerate() {
            let entry = Entry::reserve(sessions, id, || plan(index));
            rows.push(entry);
        }
        effects.extend(selected.into_iter().filter_map(|index| {
            (!matches!(rows[index as usize], Entry::Excluded(_))).then_some(Effect::Restore(index))
        }));
        if !registry.is_empty() {
            effects.extend([Effect::Hooks, Effect::Statistics]);
        }
        effects.extend([Effect::Watch, Effect::Complete]);
        Some(Self {
            origin: Arc::clone(&sessions.origin),
            rows,
            effects: Sequence::new(effects.into()),
            pending: None,
            hooks_taken: false,
            closed: false,
        })
    }

    pub fn reserve_driver(&mut self) -> Option<Driver<Effect>> {
        if self.closed {
            return None;
        }
        self.effects.reserve_driver()
    }

    pub fn authorize(&mut self, turn: &Turn<Effect>, sessions: &LiveSessions) -> bool {
        let admitted = !self.closed
            && Arc::ptr_eq(&self.origin, &sessions.origin)
            && sessions.listener_setup_open()
            && self
                .pending
                .as_ref()
                .is_none_or(|prior| prior.reply() == Some(true));
        if !self.effects.authorize(turn, admitted) {
            return false;
        }
        self.pending = Some(turn.clone());
        true
    }

    /// Only this callback can observe its pane. A late callback cannot
    /// borrow the next pane's vacancy, even with the same visible fields.
    fn active_index(&self, turn: &Turn<Effect>) -> Option<usize> {
        let Effect::Restore(index) = turn.effect() else {
            return None;
        };
        (!self.closed && self.pending.as_ref()?.same(turn) && turn.reply().is_none())
            .then_some(index as usize)
    }

    pub fn adoption(&self, turn: &Turn<Effect>) -> Option<&PaneAdoption> {
        match self.rows.get(self.active_index(turn)?)? {
            Entry::Restore(slot) => Some(slot),
            _ => None,
        }
    }

    pub fn adoption_mut(&mut self, turn: &Turn<Effect>) -> Option<&mut PaneAdoption> {
        let index = self.active_index(turn)?;
        match self.rows.get_mut(index)? {
            Entry::Restore(slot) => Some(slot),
            _ => None,
        }
    }

    pub fn recovered(&self, sessions: &LiveSessions) -> bool {
        !self.closed
            && Arc::ptr_eq(&self.origin, &sessions.origin)
            && sessions.listener_setup_open()
            && self.rows.iter().all(|entry| entry.recovered(sessions))
    }

    /// Settle every reservation even on cancellation. The complete turn
    /// needs both an acknowledgment and the final physical observations.
    pub fn finish(
        &mut self,
        sessions: &mut LiveSessions,
        registrations: usize,
        original_panes: bool,
    ) -> bool {
        if self.closed || !Arc::ptr_eq(&self.origin, &sessions.origin) {
            return false;
        }
        let mut complete = original_panes
            && registrations == self.rows.len()
            && self.recovered(sessions)
            && self.pending.as_ref().is_some_and(|turn| {
                turn.effect() == Effect::Complete && turn.reply() == Some(true)
            });
        self.closed = true;
        for entry in &self.rows {
            complete &= entry.release(sessions);
        }
        complete
    }
}

impl Entry {
    fn reserve(sessions: &mut LiveSessions, id: &Id, plan: impl FnOnce() -> Plan) -> Self {
        if let Some(existing) = sessions.capture_registration(id.clone()) {
            return Self::Existing(existing);
        }
        match plan() {
            Plan::Excluded => sessions.claim_vacancy(id.clone()).map(Self::Excluded),
            Plan::Restore { saved } => {
                PaneAdoption::claim(sessions, id.clone(), saved).map(Self::Restore)
            }
            Plan::Disputed => None,
        }
        .unwrap_or(Self::Held)
    }

    fn recovered(&self, sessions: &LiveSessions) -> bool {
        match self {
            Self::Existing(row) => {
                sessions.registration_current(row) && !sessions.cleanup_pending(&row.id)
            }
            Self::Excluded(slot) => sessions.vacancy_current(slot),
            Self::Restore(slot) => slot.completed(sessions),
            Self::Held => false,
        }
    }

    fn release(&self, sessions: &mut LiveSessions) -> bool {
        match self {
            Self::Existing(_) | Self::Held => true,
            Self::Excluded(slot) => sessions.release_vacancy(slot),
            Self::Restore(slot) => slot.release(sessions),
        }
    }
}

#[cfg(test)]
mod tests;
