use napi_derive::napi;
use reverie_core::limit_resume::{FOLLOWUP_DELAY_MS, LimitResume, Schedule};

#[napi]
#[derive(Default)]
pub struct OfficeLimitResume(LimitResume);

#[napi(object, object_from_js = false)]
pub struct OfficeResumeSchedule {
    pub at: f64,
    pub generation: u32,
}

impl From<Schedule> for OfficeResumeSchedule {
    fn from(schedule: Schedule) -> Self {
        Self {
            at: schedule.at,
            generation: schedule.generation,
        }
    }
}

#[napi]
impl OfficeLimitResume {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn enabled(&self) -> bool {
        self.0.enabled
    }

    #[napi(setter)]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.0.enabled = enabled;
    }

    #[napi(getter)]
    pub fn scheduled_at(&self) -> Option<f64> {
        self.0.scheduled_at()
    }

    #[napi(getter)]
    pub fn followup_delay(&self) -> u32 {
        FOLLOWUP_DELAY_MS
    }

    #[napi]
    pub fn accepts_detection(&self) -> bool {
        self.0.accepts_detection()
    }

    #[napi]
    pub fn observe(&mut self, reset_at: f64, now: f64) -> Option<OfficeResumeSchedule> {
        self.0.observe(reset_at, now).map(Into::into)
    }

    #[napi]
    pub fn restore(
        &mut self,
        enabled: bool,
        scheduled_at: Option<f64>,
        now: f64,
    ) -> Option<OfficeResumeSchedule> {
        self.0.restore(enabled, scheduled_at, now).map(Into::into)
    }

    #[napi]
    pub fn begin(&mut self, generation: u32) -> bool {
        self.0.begin(generation)
    }

    #[napi]
    pub fn is_resuming(&self, generation: u32) -> bool {
        self.0.is_resuming(generation)
    }

    #[napi]
    pub fn finish(&mut self, generation: u32) -> Option<u32> {
        self.0.finish(generation)
    }

    #[napi]
    pub fn cancel(&mut self, working: bool) -> bool {
        self.0.cancel(working)
    }
}
