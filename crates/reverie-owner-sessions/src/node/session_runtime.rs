//! Node transport for runtime identity, launch inspection, and CLI observations.
use super::deadline::{Deadline, DeadlineListener};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_terminal::runtime::{
    Priority, PriorityUpdate, Runtime, RuntimeSelection, RuntimeSnapshot, VersionProbe,
};
use std::{cell::RefCell, rc::Rc, time::Duration};
use tokio::sync::watch;

pub mod change;
pub mod display_model;
pub mod launch;
pub mod launch_inspection;
pub mod mode_switch;
pub mod request;
use mode_switch::OfficeModeSwitch;

// Give the laptop time to start before probing its CLI.
const DOCKER_VERSION_PROBE_DELAY: Duration = Duration::from_secs(3);

#[napi]
pub struct OfficeSessionRuntime {
    runtime: Rc<RefCell<Runtime>>,
    version_timer: Option<watch::Sender<()>>,
    launch_inspection_timer: Option<watch::Sender<()>>,
    display: display_model::ModelObservations,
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
pub struct OfficeVersionProbe {
    probe: VersionProbe,
    delayed: Option<DelayedVersionProbe>,
}

struct DelayedVersionProbe {
    deadline: Option<Deadline>,
    cancellation: watch::Receiver<()>,
}

impl OfficeVersionProbe {
    fn active(&self) -> bool {
        self.delayed
            .as_ref()
            .is_none_or(|delayed| delayed.cancellation.has_changed().is_ok())
    }
}

#[napi]
impl OfficeVersionProbe {
    #[napi]
    pub fn listen(&mut self, elapsed: DeadlineListener) {
        if let Some(deadline) = self
            .delayed
            .as_mut()
            .and_then(|probe| probe.deadline.take())
        {
            deadline.listen(elapsed);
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
        Rc::clone(&self.runtime)
    }

    fn restore_snapshot(&mut self, snapshot: &RuntimeSnapshot) {
        if self.runtime.borrow_mut().restore(snapshot) {
            self.cancel_version_probe();
            self.cancel_launch_inspection();
            self.cancel_display_config();
        }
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
        let mut runtime = Runtime::new(
            mode.to_vec(),
            accepts_prompts,
            resume_id.map(|id| id.to_vec()),
        );
        if let Some(priority) = priority {
            runtime.update_priority(PriorityUpdate {
                enabled: Some(priority.enabled),
                nice_value: Some(priority.nice_value),
            });
        }
        Self {
            runtime: Rc::new(RefCell::new(runtime)),
            version_timer: None,
            launch_inspection_timer: None,
            display: display_model::ModelObservations::default(),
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
        self.cancel_version_probe();
        self.cancel_launch_inspection();
        self.cancel_display_config();
        self.runtime
            .borrow_mut()
            .select(mode.to_vec(), accepts_prompts);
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
        let change = self.runtime.borrow_mut().observe_cli_banner(&output);
        if change.version_observed {
            self.cancel_version_probe();
        }
        change.changed
    }

    #[napi]
    pub fn version_probe(&mut self, docker: bool) -> Option<OfficeVersionProbe> {
        let probe = self.runtime.borrow().version_probe()?;
        let delayed = docker.then(|| {
            let (timer, deadline) = Deadline::start(DOCKER_VERSION_PROBE_DELAY);
            let cancellation = timer.subscribe();
            self.version_timer = Some(timer);
            DelayedVersionProbe {
                deadline: Some(deadline),
                cancellation,
            }
        });
        Some(OfficeVersionProbe { probe, delayed })
    }

    #[napi]
    pub fn cancel_version_probe(&mut self) {
        self.version_timer = None;
    }

    #[napi]
    pub fn version_probe_current(&self, probe: &OfficeVersionProbe) -> bool {
        probe.active() && self.runtime.borrow().version_probe_current(&probe.probe)
    }

    #[napi]
    pub fn observe_version(
        &mut self,
        version: Utf16String,
        probe: Option<&OfficeVersionProbe>,
    ) -> bool {
        if probe.is_some_and(|probe| !probe.active()) {
            return false;
        }
        let observed = self
            .runtime
            .borrow_mut()
            .observe_version(version.to_vec(), probe.map(|probe| &probe.probe));
        if observed {
            self.cancel_version_probe();
        }
        observed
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

#[cfg(test)]
mod tests {
    use super::OfficeSessionRuntime;

    #[test]
    fn replaced_or_canceled_laptop_probe_cannot_read_or_publish() {
        let mut runtime = OfficeSessionRuntime::new(
            "claude".encode_utf16().collect::<Vec<_>>().into(),
            true,
            None,
            None,
        );
        let replaced = runtime.version_probe(true).unwrap();
        let canceled = runtime.version_probe(true).unwrap();
        assert!(!runtime.version_probe_current(&replaced));
        assert!(runtime.version_probe_current(&canceled));
        runtime.cancel_version_probe();
        assert!(!runtime.version_probe_current(&canceled));
        let version: Vec<u16> = "2.1.27".encode_utf16().collect();
        assert!(!runtime.observe_version(version.clone().into(), Some(&replaced)));
        assert!(!runtime.observe_version(version.clone().into(), Some(&canceled)));
        let immediate = runtime.version_probe(false).unwrap();
        assert!(runtime.observe_version(version.into(), Some(&immediate)));
    }
}
