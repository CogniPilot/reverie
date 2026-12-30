//! The deadline task owns only cancellation and a callback. The live row,
//! assignment and one-use ticket remain on the Office thread.
use super::{OfficeLiveSessions, OfficeSessionRegistration};
use crate::node::deadline::{Deadline, DeadlineListener};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::live_sessions::snapshots::{
    DueSnapshot, SNAPSHOT_DELAY, SnapshotAlarm, SnapshotQueue,
};
use std::time::Instant;
use tokio::sync::watch;

type Cancel = watch::Sender<()>;
pub(super) type Saves = SnapshotQueue<Cancel>;

#[napi]
pub struct OfficeSnapshotAlarm(SnapshotAlarm<Cancel>);

#[napi(object, object_from_js = false)]
pub struct OfficeDueSnapshot {
    pub slot: u32,
    pub registration: OfficeSessionRegistration,
}

impl From<DueSnapshot> for OfficeDueSnapshot {
    fn from(snapshot: DueSnapshot) -> Self {
        Self {
            slot: snapshot.slot,
            registration: OfficeSessionRegistration(snapshot.registration),
        }
    }
}

#[napi]
impl OfficeSnapshotAlarm {
    #[napi]
    pub fn take(&self) -> Option<OfficeDueSnapshot> {
        self.0.take(Instant::now()).map(Into::into)
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn schedule_snapshot(
        &self,
        id: Utf16String,
        elapsed: DeadlineListener<false>,
    ) -> Option<OfficeSnapshotAlarm> {
        let now = Instant::now();
        let (cancel, deadline) = Deadline::start(SNAPSHOT_DELAY);
        let alarm = self.4.schedule(&self.0, id.to_vec(), now, cancel)?;
        deadline.listen(elapsed);
        Some(OfficeSnapshotAlarm(alarm))
    }

    #[napi]
    pub fn cancel_snapshot(&self, id: Utf16String) {
        self.4.cancel(&id);
    }

    #[napi]
    pub fn flush_snapshots(&self) -> Vec<OfficeDueSnapshot> {
        self.4.flush().into_iter().map(Into::into).collect()
    }
}
