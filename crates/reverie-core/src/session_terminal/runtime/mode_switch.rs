//! A CLI switch remains tied to the original runtime through a restart.
use super::{Runtime, RuntimeGeneration};

pub struct Admission {
    pub local: bool,
    pub pinned: bool,
    pub enabled: bool,
    pub occupied: bool,
    pub busy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denial {
    Placement,
    Unpinned,
    Unchanged,
    Disabled,
    Occupied,
    Busy,
    Stale,
}

enum Phase {
    Proposed(RuntimeGeneration),
    Inspecting(RuntimeGeneration),
    Selecting(RuntimeGeneration),
    Restarting(RuntimeGeneration),
    Restoring(RuntimeGeneration),
    Settled(RuntimeGeneration),
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begin {
    Select,
    Busy,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartOutcome {
    Restarted,
    Refused,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settlement {
    Publish,
    Restore,
    Hold,
    Stale,
}

pub struct ModeSwitch {
    original: Vec<u16>,
    target: Vec<u16>,
    phase: Phase,
}

impl ModeSwitch {
    pub fn plan(runtime: &Runtime, target: Vec<u16>) -> Self {
        Self {
            original: runtime.mode().to_vec(),
            target,
            phase: Phase::Proposed(runtime.generation()),
        }
    }

    pub fn original(&self) -> &[u16] {
        &self.original
    }

    pub fn admit(&mut self, facts: Admission) -> Option<Denial> {
        let Phase::Proposed(generation) = std::mem::replace(&mut self.phase, Phase::Refused) else {
            return Some(Denial::Stale);
        };
        let denial = [
            (!facts.local, Denial::Placement),
            (!facts.pinned, Denial::Unpinned),
            (self.original == self.target, Denial::Unchanged),
            (!facts.enabled, Denial::Disabled),
            (facts.occupied, Denial::Occupied),
            (facts.busy, Denial::Busy),
        ]
        .into_iter()
        .find_map(|(refused, reason)| refused.then_some(reason));
        if denial.is_none() {
            self.phase = Phase::Inspecting(generation);
        }
        denial
    }

    pub fn begin(&mut self, runtime: &Runtime, original: bool, busy: bool) -> Begin {
        let Phase::Inspecting(generation) = &self.phase else {
            return Begin::Stale;
        };
        if !original || !runtime.generation_current(generation) {
            self.phase = Phase::Refused;
            return Begin::Stale;
        }
        if busy {
            self.phase = Phase::Refused;
            return Begin::Busy;
        }
        self.phase = Phase::Selecting(runtime.generation());
        Begin::Select
    }

    pub fn select(&mut self, runtime: &mut Runtime, original: bool, accepts_prompts: bool) -> bool {
        let Phase::Selecting(generation) = &self.phase else {
            return false;
        };
        if !original || !runtime.generation_current(generation) {
            self.phase = Phase::Refused;
            return false;
        }
        runtime.select(self.target.clone(), accepts_prompts);
        self.phase = Phase::Restarting(runtime.generation());
        true
    }

    pub fn restore(
        &mut self,
        runtime: &mut Runtime,
        original: bool,
        accepts_prompts: bool,
    ) -> bool {
        let Phase::Restoring(generation) = &self.phase else {
            return false;
        };
        if !original || !runtime.generation_current(generation) {
            self.phase = Phase::Refused;
            return false;
        }
        runtime.select(self.original.clone(), accepts_prompts);
        self.phase = Phase::Settled(runtime.generation());
        true
    }

    pub fn current(&self, runtime: &Runtime) -> bool {
        match &self.phase {
            Phase::Restarting(generation) | Phase::Settled(generation) => {
                runtime.generation_current(generation)
            }
            _ => false,
        }
    }

    pub fn settle(
        &mut self,
        runtime: &Runtime,
        original: bool,
        observed: RestartOutcome,
    ) -> Settlement {
        let Phase::Restarting(generation) = &self.phase else {
            return Settlement::Stale;
        };
        if !original || !runtime.generation_current(generation) {
            self.phase = Phase::Refused;
            return Settlement::Stale;
        }
        let generation = runtime.generation();
        let (phase, settlement) = match observed {
            RestartOutcome::Restarted => (Phase::Settled(generation), Settlement::Publish),
            RestartOutcome::Refused => (Phase::Restoring(generation), Settlement::Restore),
            RestartOutcome::Unconfirmed => (Phase::Settled(generation), Settlement::Hold),
        };
        self.phase = phase;
        settlement
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn allowed_switch(runtime: &Runtime) -> ModeSwitch {
        let mut switch = ModeSwitch::plan(runtime, units("shell"));
        assert_eq!(
            switch.admit(Admission {
                local: true,
                pinned: true,
                enabled: true,
                occupied: false,
                busy: false,
            }),
            None
        );
        switch
    }

    #[test]
    fn a_reselected_source_cannot_restart_under_an_old_inspection() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        let mut switch = allowed_switch(&runtime);
        runtime.select(units("opencode"), true);
        runtime.select(units("claude"), true);
        assert_eq!(switch.begin(&runtime, true, false), Begin::Stale);
    }

    #[test]
    fn a_refused_restart_cannot_restore_over_a_reselected_target() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        let mut switch = allowed_switch(&runtime);
        assert_eq!(switch.begin(&runtime, true, false), Begin::Select);
        assert!(switch.select(&mut runtime, true, false));
        runtime.select(units("opencode"), true);
        runtime.select(units("shell"), false);
        assert_eq!(
            switch.settle(&runtime, true, RestartOutcome::Refused),
            Settlement::Stale
        );
        assert_eq!(runtime.mode(), units("shell"));
    }

    #[test]
    fn an_uncertain_restart_can_only_be_settled_once_and_never_restored() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        let mut switch = allowed_switch(&runtime);
        assert_eq!(switch.begin(&runtime, true, false), Begin::Select);
        assert!(switch.select(&mut runtime, true, false));
        assert_eq!(
            switch.settle(&runtime, true, RestartOutcome::Unconfirmed),
            Settlement::Hold
        );
        assert_eq!(
            switch.settle(&runtime, true, RestartOutcome::Refused),
            Settlement::Stale
        );
        assert!(!switch.restore(&mut runtime, true, true));
        assert_eq!(runtime.mode(), units("shell"));
    }

    #[test]
    fn target_selection_cannot_cross_a_late_source_replacement() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        let mut switch = allowed_switch(&runtime);
        assert_eq!(switch.begin(&runtime, true, false), Begin::Select);
        runtime.select(units("opencode"), true);
        runtime.select(units("claude"), true);
        assert!(!switch.select(&mut runtime, true, false));
        assert_eq!(runtime.mode(), units("claude"));
        assert!(runtime.accepts_prompts());
    }

    #[test]
    fn refusal_restores_the_original_mode_only_while_the_target_is_current() {
        let mut runtime = Runtime::new(units("claude"), true, None);
        let mut switch = allowed_switch(&runtime);
        assert_eq!(switch.begin(&runtime, true, false), Begin::Select);
        assert!(switch.select(&mut runtime, true, false));
        assert!(!runtime.accepts_prompts());
        assert_eq!(
            switch.settle(&runtime, true, RestartOutcome::Refused),
            Settlement::Restore
        );
        assert!(switch.restore(&mut runtime, true, true));
        assert!(runtime.accepts_prompts());
        assert_eq!(runtime.mode(), units("claude"));
        assert!(!switch.restore(&mut runtime, true, true));

        let mut later = allowed_switch(&runtime);
        assert_eq!(later.begin(&runtime, true, false), Begin::Select);
        assert!(later.select(&mut runtime, true, false));
        assert_eq!(
            later.settle(&runtime, true, RestartOutcome::Refused),
            Settlement::Restore
        );
        runtime.select(units("opencode"), true);
        runtime.select(units("shell"), false);
        assert!(!later.restore(&mut runtime, true, true));
        assert_eq!(runtime.mode(), units("shell"));
    }
}
