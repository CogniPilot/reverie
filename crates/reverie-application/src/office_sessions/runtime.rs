//! Own runtime selection and the observations tied to its original generation.
pub mod change;
mod display;
pub mod initialization;
mod inspection;
mod launch;
mod mode_switch;
mod state;
#[cfg(test)]
mod tests;

use crate::deadline::Deadline;
pub use display::DisplayConfigRead;
pub use inspection::{InspectionReason, InspectionSchedule, LaunchInspection, LaunchObservation};
pub use mode_switch::ModeSwitchOperation;
use reverie_core::session_terminal::runtime::{
    PriorityUpdate, Runtime, RuntimeSnapshot, VersionProbe,
};
pub use state::RuntimeBanner;
use std::{cell::RefCell, rc::Rc, time::Duration};
use tokio::sync::watch;

const DOCKER_VERSION_PROBE_DELAY: Duration = Duration::from_secs(3);

pub struct RuntimeOwner {
    runtime: Rc<RefCell<Runtime>>,
    version_timer: Option<watch::Sender<()>>,
    launch_inspection_timer: Option<watch::Sender<()>>,
    display: display::ModelObservations,
}

pub struct VersionRead {
    probe: VersionProbe,
    delayed: Option<DelayedVersion>,
}

struct DelayedVersion {
    deadline: Option<Deadline>,
    cancellation: watch::Receiver<()>,
}

impl VersionRead {
    pub fn take_deadline(&mut self) -> Option<Deadline> {
        self.delayed
            .as_mut()
            .and_then(|probe| probe.deadline.take())
    }

    fn active(&self) -> bool {
        self.delayed
            .as_ref()
            .is_none_or(|delay| delay.cancellation.has_changed().is_ok())
    }
}

impl RuntimeOwner {
    pub fn new(
        mode: Vec<u16>,
        accepts_prompts: bool,
        resume_id: Option<Vec<u16>>,
        priority: Option<PriorityUpdate>,
    ) -> Self {
        let mut runtime = Runtime::new(mode, accepts_prompts, resume_id);
        if let Some(priority) = priority {
            runtime.update_priority(priority);
        }
        Self {
            runtime: Rc::new(RefCell::new(runtime)),
            version_timer: None,
            launch_inspection_timer: None,
            display: display::ModelObservations::default(),
        }
    }

    /// Existing controls share this exact runtime, including its revocation state.
    pub fn shared(&self) -> Rc<RefCell<Runtime>> {
        Rc::clone(&self.runtime)
    }

    pub fn select(&mut self, mode: Vec<u16>, accepts_prompts: bool) {
        self.cancel_observations();
        self.runtime.borrow_mut().select(mode, accepts_prompts);
    }

    pub fn restore(&mut self, snapshot: &RuntimeSnapshot) -> bool {
        if !self.runtime.borrow_mut().restore(snapshot) {
            return false;
        }
        self.cancel_observations();
        true
    }

    fn cancel_observations(&mut self) {
        self.cancel_version_probe();
        self.cancel_launch_inspection();
        self.cancel_display_config();
    }

    pub fn observe_cli_banner(&mut self, output: &[u16]) -> bool {
        let change = self.runtime.borrow_mut().observe_cli_banner(output);
        if change.version_observed {
            self.cancel_version_probe();
        }
        change.changed
    }

    pub fn version_probe(&mut self, docker: bool) -> Option<VersionRead> {
        let probe = self.runtime.borrow().version_probe()?;
        let delayed = docker.then(|| {
            let (timer, deadline) = Deadline::start(DOCKER_VERSION_PROBE_DELAY);
            let cancellation = timer.subscribe();
            self.version_timer = Some(timer);
            DelayedVersion {
                deadline: Some(deadline),
                cancellation,
            }
        });
        Some(VersionRead { probe, delayed })
    }

    pub fn cancel_version_probe(&mut self) {
        self.version_timer = None;
    }

    pub fn version_probe_current(&self, probe: &VersionRead) -> bool {
        probe.active() && self.runtime.borrow().version_probe_current(&probe.probe)
    }

    pub fn observe_version(&mut self, version: Vec<u16>, probe: Option<&VersionRead>) -> bool {
        if probe.is_some_and(|probe| !probe.active()) {
            return false;
        }
        let observed = self
            .runtime
            .borrow_mut()
            .observe_version(version, probe.map(|probe| &probe.probe));
        if observed {
            self.cancel_version_probe();
        }
        observed
    }
}
