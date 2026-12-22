//! Keep the console's reboot offer wired to the native session-record decision.
use napi::bindgen_prelude::{Either, Utf16String};
use napi_derive::napi;
use reverie_contracts::{
    native_thread::RebootProtocol,
    reboot_restore::{self, Evidence, Selection},
};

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

#[napi(object, object_from_js = false)]
pub struct OfficeRebootOffer {
    pub working_dir: Utf16String,
    pub target: Utf16String,
}

#[napi]
pub fn office_reboot_offer(
    id: Utf16String,
    record: String,
    protocol: String,
    allow_missing_pid: bool,
) -> napi::Result<Either<OfficeRebootOffer, String>> {
    let protocol: RebootProtocol = serde_json::from_str(&protocol)
        .map_err(|_| napi::Error::from_reason("Invalid reboot restore protocol"))?;
    match reboot_restore::select(&id, &record, &protocol, allow_missing_pid)
        .map_err(|_| napi::Error::from_reason("Invalid reboot restore record"))?
    {
        Selection::Offer {
            working_dir,
            target,
        } => Ok(Either::A(OfficeRebootOffer {
            working_dir: working_dir.into(),
            target: target.into(),
        })),
        Selection::Skip(reason) => Ok(Either::B(reason.label().into())),
    }
}
