//! Node callbacks for the application-owned original launch inspection.
use super::OfficeSessionRuntime;
use napi::{
    Result, Status,
    bindgen_prelude::{Env, Promise, PromiseRaw},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_application::office_sessions::runtime::{
    InspectionReason, LaunchInspection, LaunchObservation,
};

#[napi(string_enum = "kebab-case")]
pub enum OfficeLaunchInspectionReason {
    Ok,
    Flags,
    NoCli,
    Gone,
}

impl From<InspectionReason> for OfficeLaunchInspectionReason {
    fn from(reason: InspectionReason) -> Self {
        match reason {
            InspectionReason::Ok => Self::Ok,
            InspectionReason::Flags => Self::Flags,
            InspectionReason::NoCli => Self::NoCli,
            InspectionReason::Gone => Self::Gone,
        }
    }
}

impl From<OfficeLaunchInspectionReason> for InspectionReason {
    fn from(reason: OfficeLaunchInspectionReason) -> Self {
        match reason {
            OfficeLaunchInspectionReason::Ok => Self::Ok,
            OfficeLaunchInspectionReason::Flags => Self::Flags,
            OfficeLaunchInspectionReason::NoCli => Self::NoCli,
            OfficeLaunchInspectionReason::Gone => Self::Gone,
        }
    }
}

#[napi(object)]
pub struct OfficeLaunchObservation {
    pub missing: Vec<String>,
    pub reason: OfficeLaunchInspectionReason,
}

impl From<LaunchObservation> for OfficeLaunchObservation {
    fn from(observation: LaunchObservation) -> Self {
        Self {
            missing: observation.missing,
            reason: observation.reason.into(),
        }
    }
}

impl From<OfficeLaunchObservation> for LaunchObservation {
    fn from(observation: OfficeLaunchObservation) -> Self {
        Self {
            missing: observation.missing,
            reason: observation.reason.into(),
        }
    }
}

type ReadArgv =
    ThreadsafeFunction<u32, Promise<Option<OfficeLaunchObservation>>, u32, Status, false, true>;

#[napi]
pub struct OfficeLaunchInspection(LaunchInspection);

#[napi]
impl OfficeLaunchInspection {
    #[napi]
    pub fn run<'env>(
        &mut self,
        env: &'env Env,
        read: ReadArgv,
    ) -> Result<PromiseRaw<'env, Option<OfficeLaunchObservation>>> {
        let schedule = self.0.take_schedule();
        let pid = self.0.pid();
        env.spawn_future(async move {
            let Some(schedule) = schedule else {
                return Ok(None);
            };
            schedule
                .observe(|| async {
                    Ok::<_, napi::Error>(read.call_async_catch(pid).await?.await?.map(Into::into))
                })
                .await
                .map(|observation| observation.map(Into::into))
        })
    }
}

#[napi]
impl OfficeSessionRuntime {
    #[napi]
    pub fn launch_inspection(
        &mut self,
        pid: u32,
        delay_ms: u32,
        retries: u32,
    ) -> OfficeLaunchInspection {
        OfficeLaunchInspection(self.owner.launch_inspection(pid, delay_ms, retries))
    }

    #[napi]
    pub fn launch_inspection_current(&self, inspection: &OfficeLaunchInspection) -> bool {
        self.owner.launch_inspection_current(&inspection.0)
    }

    #[napi]
    pub fn cancel_launch_inspection(&mut self) {
        self.owner.cancel_launch_inspection();
    }
}
