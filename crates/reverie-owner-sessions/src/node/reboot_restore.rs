//! Keep the console's reboot offer wired to the native session-record decision.
pub mod panes;
use napi::{
    Error, Result,
    bindgen_prelude::{ClassInstance, Function, Utf16String},
};
use napi_derive::napi;
use panes::OfficeRebootLivePanes;
use reverie_application::office_sessions::reboot_offer::{
    BootOffer, BootScan, Installed, Observation,
};
use reverie_contracts::{
    native_thread::RebootProtocol,
    reboot_restore::{OfferSnapshot, RebuildAdmission, Rejection, SavedOfferCandidate},
};
use reverie_store::main_state::SavedBootOffer;

#[napi(object, object_to_js = false)]
pub struct OfficeRebootEvidence {
    pub live_pane_count: f64,
    pub dead_session_count: f64,
    pub uptime_seconds: f64,
}

#[napi(object, object_to_js = false)]
pub struct OfficeSavedRebootRecord {
    pub record: String,
    pub protocol: String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeRebootRejection {
    pub session_id: Utf16String,
    pub reason: &'static str,
}

#[napi(object, object_from_js = false)]
#[derive(Default)]
pub struct OfficeRebootRestorePlan {
    pub restore: Vec<String>,
    pub skipped: Vec<OfficeRebootRejection>,
}

impl OfficeRebootRestorePlan {
    fn skip(&mut self, session_id: Utf16String, reason: Rejection) {
        self.skipped.push(OfficeRebootRejection {
            session_id,
            reason: reason.label(),
        });
    }
}

#[napi]
pub fn office_plan_reboot_restore(
    ids: Vec<Utf16String>,
    allow_missing_pid: bool,
    saved: Function<'_, Utf16String, Option<OfficeSavedRebootRecord>>,
    workspace_exists: Function<'_, Utf16String, bool>,
) -> napi::Result<OfficeRebootRestorePlan> {
    let mut plan = OfficeRebootRestorePlan::default();
    for id in ids {
        let Some(record) = saved.call(id.to_vec().into())? else {
            plan.skip(id, Rejection::WrongRecord);
            continue;
        };
        let saved = SavedOfferCandidate::parse(&record.record)
            .map_err(|_| Error::from_reason("Invalid reboot restore record"))?;
        let protocol = parse_protocol(&record.protocol)?;
        match saved.select(&id, &protocol, allow_missing_pid) {
            Err(reason) => plan.skip(id, reason),
            Ok(entry) => {
                let Some(path) = entry.workspace() else {
                    plan.skip(id, Rejection::MissingWorkspace);
                    continue;
                };
                if workspace_exists.call(path.to_vec().into())? {
                    plan.restore.push(entry.into_wire());
                } else {
                    plan.skip(id, Rejection::WorkspaceMissing);
                }
            }
        }
    }
    Ok(plan)
}

fn parse_protocol(wire: &str) -> napi::Result<RebootProtocol> {
    serde_json::from_str(wire)
        .map_err(|_| napi::Error::from_reason("Invalid reboot restore protocol"))
}

#[napi]
pub struct OfficeSavedBootOffer(pub(super) SavedBootOffer);

#[napi]
pub struct OfficeBootScan(pub(super) BootScan);

#[napi]
pub struct OfficeBootOffer(pub(super) Option<BootOffer>);

#[napi]
impl OfficeBootScan {
    #[napi]
    pub fn prepare(
        &self,
        saved: &OfficeSavedBootOffer,
        observed: OfficeRebootEvidence,
        resolve_protocol: Function<'_, Utf16String, String>,
    ) -> napi::Result<Option<OfficeBootOffer>> {
        let observation = Observation {
            live_pane_count: observed.live_pane_count,
            dead_session_count: observed.dead_session_count,
            uptime_seconds: observed.uptime_seconds,
        };
        let offer = self.0.prepare(&saved.0, observation, |mode| {
            parse_protocol(&resolve_protocol.call(mode.into())?)
        })?;
        Ok(offer.map(|candidate| OfficeBootOffer(Some(candidate))))
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeBootSummary {
    pub offered: u32,
    pub skipped: Vec<OfficeRebootRejection>,
}

impl From<Installed> for OfficeBootSummary {
    fn from(installed: Installed) -> Self {
        Self {
            offered: installed.offered as u32,
            skipped: installed
                .skipped
                .into_iter()
                .map(|(id, reason)| OfficeRebootRejection {
                    session_id: id.into(),
                    reason: reason.label(),
                })
                .collect(),
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeRebootObservations<'env> {
    pub owner_current: bool,
    pub live: Option<ClassInstance<'env, OfficeRebootLivePanes>>,
}

impl OfficeRebootObservations<'_> {
    pub(super) fn check(self, id: &[u16], entry: &OfferSnapshot) -> RebuildAdmission {
        entry.check_rebuild(
            id,
            self.owner_current,
            self.live.as_ref().map(|panes| &panes.0),
        )
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRebootAdmission {
    Ready,
    RebuildFailed,
    OperationUnconfirmed,
    AlreadyLive,
    CapacityReached,
    WorkspaceMissing,
}

impl From<RebuildAdmission> for OfficeRebootAdmission {
    fn from(admission: RebuildAdmission) -> Self {
        match admission {
            RebuildAdmission::Ready => Self::Ready,
            RebuildAdmission::Refused => Self::RebuildFailed,
            RebuildAdmission::OperationUnconfirmed => Self::OperationUnconfirmed,
            RebuildAdmission::AlreadyLive => Self::AlreadyLive,
        }
    }
}

#[napi]
pub fn office_admit_reboot_request(
    entry_wire: String,
    observations: OfficeRebootObservations<'_>,
) -> Result<OfficeRebootAdmission> {
    let (id, entry) = OfferSnapshot::capture(entry_wire)
        .map_err(|_| Error::from_reason("Invalid reboot restore entry"))?;
    Ok(observations.check(&id, &entry).into())
}
