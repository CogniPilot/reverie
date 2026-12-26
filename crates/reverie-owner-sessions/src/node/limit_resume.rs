mod driver;

pub use driver::{
    OfficeResumeAttempt, OfficeResumeCancellation, OfficeResumeEvent, OfficeResumeReport,
    OfficeResumeTurn,
};
use driver::{State, lock};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::provider_usage;
use reverie_core::limit_resume::{Capture, Observation, Schedule};
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

#[napi]
#[derive(Default)]
pub struct OfficeLimitResume {
    state: State,
    timer: Option<watch::Sender<()>>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeResumeSchedule {
    pub at: f64,
    pub delay_ms: f64,
    pub attempt: OfficeResumeAttempt,
    pub reset_at: f64,
    pub matched: Utf16String,
}

#[napi(string_enum = "lowercase")]
pub enum OfficeResumeCapture {
    Output,
    Scrollback,
}

#[napi]
impl OfficeLimitResume {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn enabled(&self) -> bool {
        lock(&self.state).enabled()
    }

    #[napi]
    pub fn configure(&mut self, enabled: bool) -> bool {
        if !enabled {
            self.timer = None;
        }
        lock(&self.state).configure(enabled)
    }

    #[napi(getter)]
    pub fn scheduled_at(&self) -> Option<f64> {
        lock(&self.state).scheduled_at()
    }

    #[napi]
    pub fn observe_capture(
        &mut self,
        screen: Utf16String,
        source: OfficeResumeCapture,
        now: f64,
    ) -> Option<OfficeResumeSchedule> {
        let capture = match source {
            OfficeResumeCapture::Output => Capture::Output(&screen),
            OfficeResumeCapture::Scrollback => Capture::Scrollback(&screen),
        };
        let Observation {
            schedule,
            reset_at,
            matched,
        } = lock(&self.state).observe_capture(capture, now, provider_usage::reset)?;
        Some(self.arm(schedule, now, reset_at, matched))
    }

    #[napi]
    pub fn restore(
        &mut self,
        enabled: bool,
        scheduled_at: Option<f64>,
        now: f64,
    ) -> Option<OfficeResumeSchedule> {
        let schedule = lock(&self.state).restore(enabled, scheduled_at, now);
        if !enabled {
            self.timer = None;
        }
        Some(self.arm(
            schedule?,
            now,
            scheduled_at?,
            "restored".encode_utf16().collect(),
        ))
    }

    #[napi]
    pub fn cancel(&mut self, working: bool) -> bool {
        self.timer = None;
        lock(&self.state).cancel(working)
    }

    fn arm(
        &mut self,
        schedule: Schedule,
        now: f64,
        reset_at: f64,
        matched: Vec<u16>,
    ) -> OfficeResumeSchedule {
        let delay = (schedule.at - now).ceil().max(0.0) as u64;
        let (cancel, attempt) = OfficeResumeAttempt::start(
            Arc::clone(&self.state),
            schedule.generation,
            Duration::from_millis(delay),
        );
        self.timer = Some(cancel);
        OfficeResumeSchedule {
            at: schedule.at,
            delay_ms: delay as f64,
            attempt,
            reset_at,
            matched: matched.into(),
        }
    }
}
