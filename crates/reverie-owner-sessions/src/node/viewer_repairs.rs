use napi::bindgen_prelude::{Either, Utf16String};
use napi_derive::napi;
use reverie_core::viewer_repairs::{Refusal, ViewerRepair, ViewerRepairSweep, ViewerRepairs};

#[napi]
pub struct OfficeViewerRepair(ViewerRepair);

#[napi]
pub struct OfficeViewerRepairSweep(ViewerRepairSweep);

#[napi]
impl OfficeViewerRepairSweep {
    #[napi(getter)]
    pub fn indices(&self) -> Vec<u32> {
        self.0.indices().iter().map(|&index| index as u32).collect()
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeViewerRepairStatus {
    pub connecting: bool,
    pub attempts: u32,
    pub retry_after_ms: f64,
    pub last_reason: Option<String>,
}

#[napi]
#[derive(Default)]
pub struct OfficeViewerRepairs(ViewerRepairs);

#[napi]
impl OfficeViewerRepairs {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn begin(
        &mut self,
        employee: Utf16String,
        binding: Utf16String,
        automatic: bool,
        now: f64,
    ) -> Either<OfficeViewerRepair, String> {
        match self
            .0
            .begin(employee.to_vec(), binding.to_vec(), automatic, now)
        {
            Ok(claim) => Either::A(OfficeViewerRepair(claim)),
            Err(Refusal::Busy) => Either::B("busy".into()),
            Err(Refusal::Unavailable) => Either::B("unavailable".into()),
        }
    }

    #[napi]
    pub fn status(
        &self,
        employee: Utf16String,
        binding: Utf16String,
        now: f64,
    ) -> OfficeViewerRepairStatus {
        let status = self.0.status(&employee, &binding, now);
        OfficeViewerRepairStatus {
            connecting: status.connecting,
            attempts: status.attempts,
            retry_after_ms: status.retry_after_ms,
            last_reason: status.last_reason.map(str::to_owned),
        }
    }

    #[napi]
    pub fn record(
        &mut self,
        claim: &OfficeViewerRepair,
        reason: String,
        reset_retry: bool,
    ) -> bool {
        self.0.record(&claim.0, reason, reset_retry)
    }

    #[napi]
    pub fn finish(&mut self, claim: &OfficeViewerRepair) -> bool {
        self.0.finish(&claim.0)
    }

    #[napi]
    pub fn clear_retry(&mut self, employee: Utf16String) {
        self.0.clear_retry(&employee);
    }

    #[napi]
    pub fn begin_sweep(&mut self, employees: Vec<Utf16String>) -> Option<OfficeViewerRepairSweep> {
        let ids = employees
            .into_iter()
            .map(|id| id.to_vec())
            .collect::<Vec<_>>();
        self.0.begin_sweep(&ids).map(OfficeViewerRepairSweep)
    }

    #[napi]
    pub fn sweep_used(&self, sweep: &OfficeViewerRepairSweep) -> bool {
        self.0.sweep_used(&sweep.0)
    }

    #[napi]
    pub fn finish_sweep(&mut self, sweep: &OfficeViewerRepairSweep) -> bool {
        self.0.finish_sweep(&sweep.0)
    }
}
