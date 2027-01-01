//! One mode-switch transaction stays bound to its original shared runtime.
use super::RuntimeOwner;
use reverie_core::session_terminal::runtime::{
    Runtime,
    mode_switch::{Admission, Begin, Denial, ModeSwitch, RestartOutcome, Settlement},
};
use std::{cell::RefCell, rc::Rc};

pub struct ModeSwitchOperation {
    runtime: Rc<RefCell<Runtime>>,
    change: ModeSwitch,
}

impl RuntimeOwner {
    pub fn mode_switch(&self, target: Vec<u16>) -> ModeSwitchOperation {
        let runtime = self.shared();
        let change = ModeSwitch::plan(&runtime.borrow(), target);
        ModeSwitchOperation { runtime, change }
    }
}

impl ModeSwitchOperation {
    pub fn original(&self) -> &[u16] {
        self.change.original()
    }

    pub fn admit(&mut self, facts: Admission) -> Option<Denial> {
        self.change.admit(facts)
    }

    pub fn begin(&mut self, original: bool, busy: bool) -> Begin {
        self.change.begin(&self.runtime.borrow(), original, busy)
    }

    pub fn select(&mut self, original: bool, accepts_prompts: bool) -> bool {
        self.change
            .select(&mut self.runtime.borrow_mut(), original, accepts_prompts)
    }

    pub fn restore(&mut self, original: bool, accepts_prompts: bool) -> bool {
        self.change
            .restore(&mut self.runtime.borrow_mut(), original, accepts_prompts)
    }

    pub fn current(&self) -> bool {
        self.change.current(&self.runtime.borrow())
    }

    pub fn settle(&mut self, original: bool, observed: RestartOutcome) -> Settlement {
        self.change
            .settle(&self.runtime.borrow(), original, observed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transaction_updates_only_its_original_shared_runtime() {
        let text = |value: &str| value.encode_utf16().collect::<Vec<_>>();
        let owner = RuntimeOwner::new(text("claude"), true, None, None);
        let shared = owner.shared();
        let mut change = owner.mode_switch(text("codex"));
        assert_eq!(
            change.admit(Admission {
                local: true,
                pinned: true,
                enabled: true,
                occupied: false,
                busy: false,
            }),
            None
        );
        assert_eq!(change.begin(true, false), Begin::Select);
        assert!(change.select(true, true));
        assert_eq!(shared.borrow().mode(), text("codex"));
        shared.borrow_mut().select(text("shell"), false);
        assert!(!change.current());
        assert_eq!(
            change.settle(true, RestartOutcome::Restarted),
            Settlement::Stale
        );
    }
}
