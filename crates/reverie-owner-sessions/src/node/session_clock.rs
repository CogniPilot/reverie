//! Wall-clock observations passed by the console to the native session.
use napi_derive::napi;
use reverie_core::session_clock::SessionClock;

#[napi]
pub struct OfficeSessionClock(SessionClock);

#[napi]
impl OfficeSessionClock {
    #[napi(constructor)]
    pub fn new(now: f64, restored_activity: Option<f64>) -> Self {
        Self(SessionClock::new(now, restored_activity))
    }

    #[napi(getter)]
    pub fn observed_at(&self) -> f64 {
        self.0.observed_at()
    }

    #[napi(getter)]
    pub fn published_at(&self) -> f64 {
        self.0.published_at()
    }

    #[napi(getter)]
    pub fn output_at(&self) -> Option<f64> {
        self.0.output_at()
    }

    #[napi]
    pub fn record_activity(&mut self, now: f64, explicit_action: bool) {
        self.0.record_activity(now, explicit_action);
    }

    #[napi]
    pub fn record_output(&mut self, now: f64) {
        self.0.record_output(now);
    }
}
