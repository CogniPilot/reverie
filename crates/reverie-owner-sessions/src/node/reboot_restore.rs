//! Keep the console's reboot offer wired to the native session-record decision.
use napi::{
    Error, Result,
    bindgen_prelude::{Function, Utf16String},
};
use napi_derive::napi;
use reverie_contracts::{
    native_thread::RebootProtocol,
    reboot_restore::{
        self, Evidence, LiveSessions, OfferSnapshot, RebuildAdmission, Rejection,
        SavedOfferCandidate, Selection,
    },
};
use reverie_store::main_state::SavedBootOffer;

#[napi(object)]
pub struct OfficeRebootEvidence {
    pub live_pane_count: f64,
    pub dead_session_count: f64,
    pub uptime_seconds: f64,
    pub init_started_at: Option<f64>,
    pub newest_persisted_activity_at: f64,
    pub now: f64,
}

#[napi]
pub fn office_suggests_reboot(evidence: OfficeRebootEvidence) -> bool {
    Evidence {
        live_pane_count: evidence.live_pane_count,
        dead_session_count: evidence.dead_session_count,
        uptime_seconds: evidence.uptime_seconds,
        init_started_at: evidence.init_started_at,
        newest_persisted_activity_at: evidence.newest_persisted_activity_at,
        now: evidence.now,
    }
    .suggests_reboot()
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

    fn accept(
        &mut self,
        id: Utf16String,
        selection: Selection,
        workspace_exists: &Function<'_, Utf16String, bool>,
    ) -> napi::Result<()> {
        match selection {
            Selection::Offer { working_dir, wire } => {
                if workspace_exists.call(working_dir.into())? {
                    self.restore.push(wire);
                } else {
                    self.skip(id, Rejection::WorkspaceMissing);
                }
            }
            Selection::Skip(reason) => self.skip(id, reason),
        }
        Ok(())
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
        let selection = select(&id, &record, allow_missing_pid)?;
        plan.accept(id, selection, &workspace_exists)?;
    }
    Ok(plan)
}

fn select(
    id: &[u16],
    saved: &OfficeSavedRebootRecord,
    allow_missing_pid: bool,
) -> napi::Result<Selection> {
    let protocol = parse_protocol(&saved.protocol)?;
    reboot_restore::select(id, &saved.record, &protocol, allow_missing_pid)
        .map_err(|_| napi::Error::from_reason("Invalid reboot restore record"))
}

fn parse_protocol(wire: &str) -> napi::Result<RebootProtocol> {
    serde_json::from_str(wire)
        .map_err(|_| napi::Error::from_reason("Invalid reboot restore protocol"))
}

#[napi]
pub struct OfficeSavedBootOffer(pub(super) SavedBootOffer);

#[napi]
impl OfficeSavedBootOffer {
    #[napi(getter)]
    pub fn latest_activity(&self) -> Option<f64> {
        self.0.latest_activity()
    }

    #[napi]
    pub fn plan(
        &self,
        resolve_protocol: Function<'_, Utf16String, String>,
        workspace_exists: Function<'_, Utf16String, bool>,
    ) -> napi::Result<OfficeRebootRestorePlan> {
        let mut plan = OfficeRebootRestorePlan::default();
        for (id, row) in self.0.rows() {
            let Some(row) = row else {
                plan.skip(id.to_vec().into(), Rejection::WrongRecord);
                continue;
            };
            let saved = SavedOfferCandidate::parse(row)
                .map_err(|_| napi::Error::from_reason("Invalid reboot restore record"))?;
            let mode = saved
                .mode()
                .map_or_else(|| "claude".encode_utf16().collect(), <[u16]>::to_vec);
            let protocol = parse_protocol(&resolve_protocol.call(mode.into())?)?;
            plan.accept(
                id.to_vec().into(),
                saved.select(id, &protocol, false),
                &workspace_exists,
            )?;
        }
        Ok(plan)
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeRestoreOfferIdentity {
    pub session_id: Utf16String,
    pub resume_conversation_id: Utf16String,
}

#[napi(object, object_to_js = false)]
pub struct OfficeRebootObservations {
    pub owner_current: bool,
    pub live: Option<OfficeRebootLivePanes>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeRebootLivePanes {
    pub sessions: Vec<Utf16String>,
    pub conversations: Vec<Utf16String>,
}

impl OfficeRebootObservations {
    pub(super) fn check(self, id: &[u16], entry: &OfferSnapshot) -> RebuildAdmission {
        let live = self
            .live
            .map(|panes| live_sessions(panes.sessions, panes.conversations));
        entry.check_rebuild(id, self.owner_current, live.as_ref())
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
    observations: OfficeRebootObservations,
) -> Result<OfficeRebootAdmission> {
    let (id, entry) = OfferSnapshot::capture(entry_wire)
        .map_err(|_| Error::from_reason("Invalid reboot restore entry"))?;
    Ok(observations.check(&id, &entry).into())
}

#[napi]
pub fn office_reboot_workspace_admission(
    capacity_available: Function<'_, (), bool>,
    workspace_exists: Function<'_, (), bool>,
) -> Result<OfficeRebootAdmission> {
    if !capacity_available.call(())? {
        return Ok(OfficeRebootAdmission::CapacityReached);
    }
    if !workspace_exists.call(())? {
        return Ok(OfficeRebootAdmission::WorkspaceMissing);
    }
    Ok(OfficeRebootAdmission::Ready)
}

#[napi]
pub fn office_reboot_restore_conflicts(
    offers: Vec<OfficeRestoreOfferIdentity>,
    sessions: Vec<Utf16String>,
    conversations: Vec<Utf16String>,
) -> Vec<bool> {
    let live = live_sessions(sessions, conversations);
    offers
        .iter()
        .map(|offer| live.conflicts(&offer.session_id, &offer.resume_conversation_id))
        .collect()
}

fn live_sessions(sessions: Vec<Utf16String>, conversations: Vec<Utf16String>) -> LiveSessions {
    LiveSessions::observed(
        sessions.into_iter().map(|id| id.to_vec()).collect(),
        conversations.into_iter().map(|id| id.to_vec()).collect(),
    )
}
