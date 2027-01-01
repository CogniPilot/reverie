//! Live runtime values projected for callers of the shared application owner.
use super::RuntimeOwner;
use reverie_core::session_terminal::runtime::{Priority, PriorityUpdate, RuntimeSelection};

pub struct RuntimeBanner {
    pub model: Vec<u16>,
    pub account_type: Vec<u16>,
    pub latest_version: Vec<u16>,
}

impl RuntimeOwner {
    pub fn mode(&self) -> Vec<u16> {
        self.runtime.borrow().mode().to_vec()
    }

    pub fn accepts_prompts(&self) -> bool {
        self.runtime.borrow().accepts_prompts()
    }

    pub fn resume_id(&self) -> Option<Vec<u16>> {
        self.runtime.borrow().resume_id().map(<[u16]>::to_vec)
    }

    pub fn set_resume_id(&mut self, id: Option<Vec<u16>>) {
        self.runtime.borrow_mut().set_resume_id(id);
    }

    pub fn generation(&self) -> RuntimeSelection {
        self.runtime.borrow().capture_selection()
    }

    pub fn generation_current(&self, generation: &RuntimeSelection) -> bool {
        self.runtime.borrow().selection_current(generation)
    }

    pub fn version(&self) -> Option<Vec<u16>> {
        self.runtime.borrow().version().map(<[u16]>::to_vec)
    }

    pub fn cli_banner(&self) -> RuntimeBanner {
        let runtime = self.runtime.borrow();
        let banner = runtime.cli_banner();
        RuntimeBanner {
            model: banner.model.clone(),
            account_type: banner.account_type.clone(),
            latest_version: banner.latest_version.clone(),
        }
    }

    pub fn needs_cli_banner(&self) -> bool {
        self.runtime.borrow().needs_cli_banner()
    }

    pub fn priority(&self) -> Priority {
        self.runtime.borrow().priority()
    }

    pub fn update_priority(&self, update: PriorityUpdate) {
        self.runtime.borrow_mut().update_priority(update);
    }
}
