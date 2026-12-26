//! Node transport for the native launch reservation.
pub mod effects;

use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::runtime_flights::launch::{
    Holder, HolderDecision, LaunchClaim, LaunchFlights, Refusal, Retention,
};

#[napi]
pub struct OfficeLaunchClaim(LaunchClaim);

#[napi]
#[derive(Default)]
pub struct OfficeLaunchFlights(LaunchFlights);

#[napi(object, object_from_js = false)]
pub struct OfficeLaunchAdmission {
    pub claim: Option<OfficeLaunchClaim>,
    pub refusal: Option<String>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeLaunchHolder {
    pub session: Utf16String,
    pub thread: Option<Utf16String>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeLaunchHolderDecision {
    pub status: String,
    pub index: Option<u32>,
}

#[napi]
impl OfficeLaunchFlights {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn claim(
        &mut self,
        employee: Option<Utf16String>,
        thread: Option<Utf16String>,
        now: f64,
    ) -> OfficeLaunchAdmission {
        match self.0.claim(
            employee.map(|id| id.to_vec()),
            thread.map(|id| id.to_vec()),
            now,
        ) {
            Ok(claim) => OfficeLaunchAdmission {
                claim: Some(OfficeLaunchClaim(claim)),
                refusal: None,
            },
            Err(refusal) => OfficeLaunchAdmission {
                claim: None,
                refusal: Some(
                    match refusal {
                        Refusal::EmployeeBusy => "employee-busy",
                        Refusal::ThreadBusy => "thread-busy",
                        Refusal::Unavailable => "unavailable",
                    }
                    .into(),
                ),
            },
        }
    }

    #[napi]
    pub fn current(&self, claim: &OfficeLaunchClaim, now: f64) -> bool {
        self.0.current(&claim.0, now)
    }

    #[napi]
    pub fn plan_holder(
        &self,
        claim: &OfficeLaunchClaim,
        holders: Vec<OfficeLaunchHolder>,
        replaces: Option<Utf16String>,
        agent_caller: bool,
        now: f64,
    ) -> OfficeLaunchHolderDecision {
        let holders: Vec<_> = holders
            .into_iter()
            .map(|row| Holder {
                session: row.session.to_vec(),
                thread: row.thread.map(|thread| thread.to_vec()),
            })
            .collect();
        let (status, index) =
            match self
                .0
                .plan_holder(&claim.0, &holders, replaces.as_deref(), agent_caller, now)
            {
                HolderDecision::Ready => ("ready", None),
                HolderDecision::Changed => ("changed", None),
                HolderDecision::Stop(index) => ("stop", Some(index)),
                HolderDecision::Blocked { index, owner_only } => (
                    if owner_only { "owner-only" } else { "blocked" },
                    Some(index),
                ),
            };
        OfficeLaunchHolderDecision {
            status: status.into(),
            index: index.and_then(|index| u32::try_from(index).ok()),
        }
    }

    #[napi]
    pub fn begin_stop(&mut self, claim: &OfficeLaunchClaim, now: f64) -> bool {
        self.0.begin_stop(&claim.0, now)
    }

    #[napi]
    pub fn finish_stop(&mut self, claim: &OfficeLaunchClaim) -> bool {
        self.0.finish_stop(&claim.0)
    }

    #[napi]
    pub fn retain_unconfirmed(&mut self, claim: &OfficeLaunchClaim) -> String {
        match self.0.retain_unconfirmed(&claim.0) {
            Retention::Held => "held",
            Retention::OwnershipLost => "ownership-lost",
            Retention::NotApplicable => "not-applicable",
        }
        .into()
    }

    #[napi]
    pub fn release(&mut self, claim: &OfficeLaunchClaim) -> bool {
        self.0.release(&claim.0)
    }
}
