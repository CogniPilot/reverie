//! Retain the saved record for each native reboot restore reservation.
pub mod laptop;

use super::reboot_restore::{
    OfficeBootOffer, OfficeBootScan, OfficeBootSummary, OfficeRebootAdmission,
    OfficeRebootObservations,
};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_application::office_sessions::{
    reboot_offer::BootScan,
    reboot_request::{Caller, Decision, Review},
};
use reverie_contracts::reboot_restore::{OfferSnapshot, RebuildAdmission};
use reverie_core::reboot_plan::{AutomaticPass, Flight, Plan};

#[napi]
#[derive(Default)]
pub struct OfficeRebootPlan(Plan<OfferSnapshot>);

#[napi]
pub struct OfficeRebootFlight(Flight);

#[napi]
impl OfficeRebootFlight {
    #[napi(getter)]
    pub fn owner(&self) -> Option<Utf16String> {
        self.0.owner().map(|owner| owner.to_vec().into())
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeRebootCaller {
    pub username: Utf16String,
    pub admin: bool,
    pub multi_user: bool,
    pub flight_owner: Option<Utf16String>,
}

impl From<OfficeRebootCaller> for Caller {
    fn from(value: OfficeRebootCaller) -> Self {
        Self {
            username: value.username.to_vec(),
            admin: value.admin,
            multi_user: value.multi_user,
            flight_owner: value.flight_owner.map(|id| id.to_vec()),
        }
    }
}

#[napi]
pub struct OfficeRebootRequest(Option<Review>);

#[napi]
impl OfficeRebootRequest {
    #[napi(getter)]
    pub fn ids(&self) -> Result<Vec<Utf16String>> {
        let review = self.0.as_ref().ok_or_else(spent_request)?;
        Ok(review.ids().iter().map(|id| id.clone().into()).collect())
    }
}

fn spent_request() -> Error {
    Error::from_reason("The reboot request has already been settled")
}

#[napi(
    discriminant = "kind",
    discriminant_case = "lowercase",
    object_from_js = false
)]
pub enum OfficeRebootReply {
    Banner {
        wire: String,
    },
    Dismissed {
        dismissed: u32,
    },
    Changed,
    Busy,
    Restore {
        flight: OfficeRebootFlight,
        entries: Vec<String>,
    },
}

impl From<Decision> for OfficeRebootReply {
    fn from(value: Decision) -> Self {
        match value {
            Decision::Banner(wire) => Self::Banner { wire },
            Decision::Dismissed(dismissed) => Self::Dismissed {
                dismissed: dismissed as u32,
            },
            Decision::Changed => Self::Changed,
            Decision::Busy => Self::Busy,
            Decision::Restore { flight, entries } => Self::Restore {
                flight: OfficeRebootFlight(flight),
                entries,
            },
        }
    }
}

#[napi]
pub struct OfficeRebootPass(AutomaticPass);

#[napi(object, object_from_js = false)]
pub struct OfficeRebootRow {
    pub id: Utf16String,
    pub owner: Option<Utf16String>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeRebootView {
    pub revision: String,
    pub rows: Vec<OfficeRebootRow>,
}

#[napi]
impl OfficeRebootPlan {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn begin_boot(&self) -> OfficeBootScan {
        OfficeBootScan(BootScan::begin(&self.0))
    }

    #[napi]
    pub fn install_boot(
        &mut self,
        prepared: &mut OfficeBootOffer,
        now: f64,
    ) -> Result<Option<OfficeBootSummary>> {
        let offer = prepared.0.take().ok_or_else(spent_request)?;
        Ok(offer.install(&mut self.0, now).map(Into::into))
    }

    #[napi]
    pub fn set(&mut self, entries: Vec<String>, now: f64) -> Result<()> {
        let snapshots = entries
            .into_iter()
            .map(OfferSnapshot::capture)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| Error::from_reason("Invalid reboot restore entry"))?;
        self.0.replace(snapshots, now);
        Ok(())
    }

    #[napi]
    pub fn review(
        &mut self,
        caller: OfficeRebootCaller,
        operation: String,
        now: f64,
        body: Option<String>,
    ) -> Option<OfficeRebootRequest> {
        Review::prepare(&mut self.0, caller.into(), &operation, body.as_deref(), now)
            .map(|review| OfficeRebootRequest(Some(review)))
    }

    #[napi]
    pub fn settle(
        &mut self,
        request: &mut OfficeRebootRequest,
        personal: Vec<Utf16String>,
        now: f64,
    ) -> Result<OfficeRebootReply> {
        let review = request.0.take().ok_or_else(spent_request)?;
        Ok(review.settle(&mut self.0, keys(personal), now).into())
    }

    #[napi]
    pub fn view(
        &mut self,
        include_held: bool,
        now: f64,
        automatic_only: bool,
        flight: Option<&OfficeRebootFlight>,
    ) -> OfficeRebootView {
        self.0.expire(now);
        let rows = self
            .0
            .rows(include_held)
            .filter(|(id, _)| flight.is_none_or(|f| self.0.may_take(&f.0, id)))
            .filter(|(_, entry)| !automatic_only || entry.automatic())
            .map(|(id, entry)| OfficeRebootRow {
                id: id.clone().into(),
                owner: entry.owner().map(|owner| owner.to_vec().into()),
            })
            .collect();
        OfficeRebootView {
            revision: self.0.revision().to_string(),
            rows,
        }
    }

    #[napi]
    pub fn selected(&self, revision: String, ids: Vec<Utf16String>) -> Result<Vec<String>> {
        self.require_revision(&revision)?;
        Ok(self
            .0
            .selected(keys(ids))
            .map(|(_, entry)| entry.wire().to_owned())
            .collect())
    }

    #[napi]
    pub fn automatic_pass(
        &self,
        revision: String,
        ids: Vec<Utf16String>,
    ) -> Result<OfficeRebootPass> {
        self.require_revision(&revision)?;
        Ok(OfficeRebootPass(self.0.automatic_pass(
            keys(ids),
            OfferSnapshot::automatic,
            OfferSnapshot::owner,
        )))
    }

    #[napi]
    pub fn next_automatic(
        &mut self,
        pass: &mut OfficeRebootPass,
        now: f64,
    ) -> Option<OfficeRebootFlight> {
        self.0.expire(now);
        self.0.next_automatic(&mut pass.0).map(OfficeRebootFlight)
    }

    #[napi]
    pub fn take(
        &mut self,
        flight: &OfficeRebootFlight,
        revision: String,
        ids: Vec<Utf16String>,
        automatic_only: bool,
    ) -> Result<Vec<String>> {
        self.require_revision(&revision)?;
        Ok(self
            .0
            .take(&flight.0, keys(ids), |entry| {
                !automatic_only || entry.automatic()
            })
            .into_iter()
            .map(|entry| entry.wire().to_owned())
            .collect())
    }

    #[napi]
    pub fn dismiss(&mut self, revision: String, ids: Vec<Utf16String>) -> Result<u32> {
        self.require_revision(&revision)?;
        Ok(self.0.dismiss(keys(ids)).len() as u32)
    }

    #[napi]
    pub fn current(&mut self, flight: &OfficeRebootFlight, id: Utf16String, now: f64) -> bool {
        self.0.expire(now);
        self.0.current(&flight.0, id.as_ref())
    }

    #[napi]
    pub fn admit_rebuild(
        &mut self,
        flight: &OfficeRebootFlight,
        id: Utf16String,
        now: f64,
        observations: OfficeRebootObservations<'_>,
    ) -> OfficeRebootAdmission {
        self.0.expire(now);
        let Some(entry) = self.0.claimed_entry(&flight.0, id.as_ref()) else {
            return OfficeRebootAdmission::RebuildFailed;
        };
        let admission = observations.check(id.as_ref(), entry);
        if admission == RebuildAdmission::AlreadyLive {
            self.0.consume(&flight.0, id.as_ref());
        }
        admission.into()
    }

    #[napi]
    pub fn consume(&mut self, flight: &OfficeRebootFlight, id: Utf16String) {
        self.0.consume(&flight.0, id.as_ref());
    }

    #[napi]
    pub fn begin(&mut self, owner: Option<Utf16String>) -> Option<OfficeRebootFlight> {
        self.0
            .begin(owner.map(|value| value.to_vec()))
            .map(OfficeRebootFlight)
    }

    #[napi]
    pub fn finish(&mut self, flight: &OfficeRebootFlight, now: f64) {
        self.0.expire(now);
        self.0.finish(&flight.0, now);
    }

    #[napi]
    pub fn reset(&mut self) {
        self.0.reset();
    }
}

impl OfficeRebootPlan {
    fn require_revision(&self, revision: &str) -> Result<()> {
        if revision.parse::<u64>().ok() == Some(self.0.revision()) {
            Ok(())
        } else {
            Err(Error::from_reason(
                "The reboot restore offer changed during selection",
            ))
        }
    }
}

fn keys(ids: Vec<Utf16String>) -> Vec<Vec<u16>> {
    ids.into_iter().map(|id| id.to_vec()).collect()
}
