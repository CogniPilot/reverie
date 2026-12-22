//! Capacity retry decisions for a paired Office session.
use napi_derive::napi;
use reverie_pane_activity::capacity::{
    CAPACITY_CHECK_DELAY_MS, CAPACITY_RETRY_PROMPT, CapacityEvent, CapacityRetry, CapacityView,
    Fire, capacity_stall_line,
};

#[napi]
pub fn office_capacity_stall_line(screen: Option<String>, glyph: String) -> Option<String> {
    capacity_stall_line(screen.as_deref(), &glyph)
}

#[napi(object)]
pub struct OfficeCapacityObservation {
    pub stopped: bool,
    pub working: bool,
    pub screen: Option<String>,
    pub glyph: String,
}

impl OfficeCapacityObservation {
    fn view(&self) -> CapacityView<'_> {
        CapacityView {
            stopped: self.stopped,
            working: self.working,
            screen: self.screen.as_deref(),
            glyph: &self.glyph,
        }
    }
}

#[napi(object)]
pub struct OfficeCapacitySchedule {
    pub line: String,
    pub attempt: u32,
    pub delay_ms: Option<u32>,
}

#[napi(object)]
pub struct OfficeCapacityAttempt {
    pub attempt: u32,
    pub prompt: String,
}

#[napi]
pub struct OfficeCapacityRetry(CapacityRetry);

#[napi]
impl OfficeCapacityRetry {
    #[napi(constructor)]
    pub fn new(delays: Option<Vec<u32>>) -> Self {
        Self(delays.map_or_else(CapacityRetry::default, |delays| {
            CapacityRetry::new(delays.into_iter().map(u64::from).collect())
        }))
    }

    #[napi]
    pub fn paused(&self) -> bool {
        self.0.paused()
    }

    #[napi]
    pub fn pause(&mut self) -> f64 {
        self.0.pause() as f64
    }

    #[napi]
    pub fn release(&mut self, hold: f64) -> bool {
        self.0.release(hold as u64)
    }

    #[napi]
    pub fn note_output(&mut self, text: String) -> Option<u32> {
        self.0
            .note_output(&text)
            .then_some(CAPACITY_CHECK_DELAY_MS as u32)
    }

    #[napi]
    pub fn can_observe(&self, stopped: bool, working: bool, firing: bool) -> bool {
        self.0.can_observe(stopped, working, firing)
    }

    #[napi]
    pub fn check(
        &mut self,
        observation: OfficeCapacityObservation,
        timer: bool,
    ) -> Option<OfficeCapacitySchedule> {
        let view = observation.view();
        match if timer {
            self.0.check_due(&view)
        } else {
            self.0.check(&view)
        }? {
            CapacityEvent::Scheduled {
                attempt,
                delay_ms,
                line,
            } => Some(OfficeCapacitySchedule {
                line,
                attempt: attempt as u32,
                delay_ms: Some(delay_ms as u32),
            }),
            CapacityEvent::GaveUp { attempts, line } => Some(OfficeCapacitySchedule {
                line,
                attempt: attempts as u32,
                delay_ms: None,
            }),
            CapacityEvent::Retried { .. } => None,
        }
    }

    #[napi]
    pub fn fire(
        &mut self,
        observation: OfficeCapacityObservation,
    ) -> Option<OfficeCapacityAttempt> {
        match self.0.fire(&observation.view()) {
            Fire::Send { attempt } => Some(OfficeCapacityAttempt {
                attempt: attempt as u32,
                prompt: CAPACITY_RETRY_PROMPT.to_owned(),
            }),
            Fire::Skip | Fire::Forget => None,
        }
    }

    #[napi]
    pub fn limit(&self) -> u32 {
        self.0.limit() as u32
    }

    #[napi]
    pub fn destroy(&mut self) {
        self.0.destroy();
    }
}
