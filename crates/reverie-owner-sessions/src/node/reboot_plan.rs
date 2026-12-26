//! Retain the saved record for each native reboot restore reservation.
use super::reboot_restore::{OfficeRebootAdmission, OfficeRebootObservations};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::reboot_restore::{OfferSnapshot, RebuildAdmission};
use reverie_core::reboot_plan::{Flight, Plan};

#[napi]
#[derive(Default)]
pub struct OfficeRebootPlan(Plan<OfferSnapshot>);

#[napi]
pub struct OfficeRebootFlight(Flight);

#[napi(object, object_from_js = false)]
pub struct OfficeRebootRow {
    pub id: Utf16String,
    pub owner: Option<Utf16String>,
    pub entry: String,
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
    pub fn view(&mut self, include_held: bool, now: f64, automatic_only: bool) -> OfficeRebootView {
        self.0.expire(now);
        let rows = self
            .0
            .rows(include_held)
            .filter(|(_, entry)| !automatic_only || entry.automatic())
            .map(|(id, entry)| OfficeRebootRow {
                id: id.clone().into(),
                owner: entry.owner().map(|owner| owner.to_vec().into()),
                entry: entry.wire().to_owned(),
            })
            .collect();
        OfficeRebootView {
            revision: self.0.revision().to_string(),
            rows,
        }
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
        observations: OfficeRebootObservations,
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
