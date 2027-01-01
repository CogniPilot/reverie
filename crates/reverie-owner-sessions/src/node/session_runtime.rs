//! Node transport for the application-owned runtime and its observations.
use super::deadline::{Deadline, DeadlineListener};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::runtime::{RuntimeOwner, VersionRead};
use reverie_core::session_terminal::runtime::{
    Priority, PriorityUpdate, Runtime, RuntimeSelection, RuntimeSnapshot,
};
use std::{cell::RefCell, rc::Rc};

pub mod change;
pub mod display_model;
pub mod launch;
pub mod launch_inspection;
pub mod mode_switch;
pub mod request;
use mode_switch::OfficeModeSwitch;

#[napi]
pub struct OfficeSessionRuntime {
    // This is a view of the owner's exact core runtime, never a copied runtime.
    runtime: Rc<RefCell<Runtime>>,
    owner: RuntimeOwner,
}

#[napi]
pub struct OfficeRuntimeGeneration(RuntimeSelection);

#[napi(object, object_from_js = false)]
pub struct OfficeCliBanner {
    pub model: Utf16String,
    pub account_type: Utf16String,
    pub latest_version: Utf16String,
}

#[napi]
pub struct OfficeVersionProbe(VersionRead);

#[napi]
impl OfficeVersionProbe {
    #[napi]
    pub fn listen(&mut self, elapsed: DeadlineListener) {
        if let Some(deadline) = self.0.take_deadline() {
            Deadline::from_core(deadline).listen(elapsed);
        }
    }
}

#[napi(object)]
pub struct OfficeSessionPriority {
    pub enabled: bool,
    pub nice_value: f64,
}

impl From<Priority> for OfficeSessionPriority {
    fn from(priority: Priority) -> Self {
        Self {
            enabled: priority.enabled(),
            nice_value: priority.nice_value(),
        }
    }
}

impl OfficeSessionRuntime {
    pub(super) fn shared(&self) -> Rc<RefCell<Runtime>> {
        self.owner.shared()
    }

    fn restore_snapshot(&mut self, snapshot: &RuntimeSnapshot) {
        self.owner.restore(snapshot);
    }
}

#[napi]
impl OfficeSessionRuntime {
    #[napi(constructor)]
    pub fn new(
        mode: Utf16String,
        accepts_prompts: bool,
        resume_id: Option<Utf16String>,
        priority: Option<OfficeSessionPriority>,
    ) -> Self {
        let owner = RuntimeOwner::new(
            mode.to_vec(),
            accepts_prompts,
            resume_id.map(|id| id.to_vec()),
            priority.map(|priority| PriorityUpdate {
                enabled: Some(priority.enabled),
                nice_value: Some(priority.nice_value),
            }),
        );
        Self {
            runtime: owner.shared(),
            owner,
        }
    }

    #[napi(getter)]
    pub fn mode(&self) -> Utf16String {
        self.runtime.borrow().mode().to_vec().into()
    }

    #[napi(getter)]
    pub fn accepts_prompts(&self) -> bool {
        self.runtime.borrow().accepts_prompts()
    }

    #[napi(getter)]
    pub fn resume_id(&self) -> Option<Utf16String> {
        self.runtime
            .borrow()
            .resume_id()
            .map(|id| id.to_vec().into())
    }

    #[napi]
    pub fn set_resume_id(&mut self, id: Option<Utf16String>) {
        self.runtime
            .borrow_mut()
            .set_resume_id(id.map(|id| id.to_vec()));
    }

    #[napi]
    pub fn select(&mut self, mode: Utf16String, accepts_prompts: bool) {
        self.owner.select(mode.to_vec(), accepts_prompts);
    }

    #[napi]
    pub fn mode_switch(&self, target: Utf16String) -> OfficeModeSwitch {
        OfficeModeSwitch::plan(self.shared(), target)
    }

    #[napi]
    pub fn generation(&self) -> OfficeRuntimeGeneration {
        OfficeRuntimeGeneration(self.runtime.borrow().capture_selection())
    }

    #[napi]
    pub fn generation_current(&self, generation: &OfficeRuntimeGeneration) -> bool {
        self.runtime.borrow().selection_current(&generation.0)
    }

    #[napi(getter)]
    pub fn version(&self) -> Option<Utf16String> {
        self.runtime
            .borrow()
            .version()
            .map(|version| version.to_vec().into())
    }

    #[napi(getter)]
    pub fn cli_banner(&self) -> OfficeCliBanner {
        let runtime = self.runtime.borrow();
        let banner = runtime.cli_banner();
        OfficeCliBanner {
            model: banner.model.clone().into(),
            account_type: banner.account_type.clone().into(),
            latest_version: banner.latest_version.clone().into(),
        }
    }

    #[napi(getter)]
    pub fn needs_cli_banner(&self) -> bool {
        self.runtime.borrow().needs_cli_banner()
    }

    #[napi]
    pub fn observe_cli_banner(&mut self, output: Utf16String) -> bool {
        self.owner.observe_cli_banner(&output)
    }

    #[napi]
    pub fn version_probe(&mut self, docker: bool) -> Option<OfficeVersionProbe> {
        self.owner.version_probe(docker).map(OfficeVersionProbe)
    }

    #[napi]
    pub fn cancel_version_probe(&mut self) {
        self.owner.cancel_version_probe();
    }

    #[napi]
    pub fn version_probe_current(&self, probe: &OfficeVersionProbe) -> bool {
        self.owner.version_probe_current(&probe.0)
    }

    #[napi]
    pub fn observe_version(
        &mut self,
        version: Utf16String,
        probe: Option<&OfficeVersionProbe>,
    ) -> bool {
        self.owner
            .observe_version(version.to_vec(), probe.map(|probe| &probe.0))
    }

    #[napi(getter)]
    pub fn priority(&self) -> OfficeSessionPriority {
        self.runtime.borrow().priority().into()
    }

    #[napi]
    pub fn update_priority(&self, enabled: Option<bool>, nice_value: Option<f64>) {
        self.runtime.borrow_mut().update_priority(PriorityUpdate {
            enabled,
            nice_value,
        });
    }
}
