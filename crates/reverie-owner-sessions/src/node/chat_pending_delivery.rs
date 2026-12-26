//! Synchronous adapter for the one native pending delivery store.
use napi_derive::napi;
use reverie_store::chat_pending_delivery::{Error, Receipt, State, Store, WakeClaim};
use std::path::Path;

#[napi(object)]
pub struct OfficePendingReceipt {
    pub id: String,
    pub session_id: String,
    pub room_id: String,
    pub message_id: String,
    pub passive: bool,
    pub at: f64,
    pub state: String,
}

#[napi(object)]
pub struct OfficeWakeClaim {
    pub prompt: Option<String>,
    pub stale_ids: Option<Vec<String>>,
}

impl From<WakeClaim> for OfficeWakeClaim {
    fn from(claim: WakeClaim) -> Self {
        match claim {
            WakeClaim::Ready(prompt) => Self {
                prompt: Some(prompt),
                stale_ids: None,
            },
            WakeClaim::Stale(ids) => Self {
                prompt: None,
                stale_ids: Some(ids),
            },
        }
    }
}

#[napi]
pub struct OfficePendingDeliveries {
    store: Option<Store>,
    quarantined: Option<String>,
}

#[napi]
impl OfficePendingDeliveries {
    #[napi(factory)]
    pub fn open(file: String, recover: bool) -> napi::Result<Self> {
        let (store, quarantined) = Store::open(Path::new(&file), recover).map_err(native_error)?;
        Ok(Self {
            store: Some(store),
            quarantined: quarantined.map(|path| path.to_string_lossy().into_owned()),
        })
    }

    #[napi(getter)]
    pub fn quarantined(&self) -> Option<String> {
        self.quarantined.clone()
    }

    #[napi]
    pub fn list(&self) -> napi::Result<Vec<OfficePendingReceipt>> {
        let receipts = store_live(self.store.as_ref())?
            .list()
            .map_err(native_error)?;
        Ok(receipts
            .into_iter()
            .map(OfficePendingReceipt::from)
            .collect())
    }

    #[napi]
    pub fn add(&self, entry: OfficePendingReceipt) -> napi::Result<()> {
        store_live(self.store.as_ref())?
            .add(&entry.try_into()?)
            .map_err(native_error)
    }

    #[napi]
    pub fn claim(
        &mut self,
        session: String,
        ids: Vec<String>,
    ) -> napi::Result<Option<OfficeWakeClaim>> {
        store_live(self.store.as_mut())?
            .claim(&session, &ids)
            .map(|claim| claim.map(OfficeWakeClaim::from))
            .map_err(native_error)
    }

    #[napi]
    pub fn requeue_unissued(&mut self, session: String, ids: Vec<String>) -> napi::Result<()> {
        store_live(self.store.as_mut())?
            .requeue_unissued(&session, &ids)
            .map_err(native_error)
    }

    #[napi]
    pub fn remove(&mut self, ids: Vec<String>) -> napi::Result<()> {
        if let Some(store) = &mut self.store {
            store.remove(&ids).map_err(native_error)?;
        }
        Ok(())
    }

    #[napi]
    pub fn acknowledge(
        &mut self,
        session: String,
        room: String,
        ids: Vec<String>,
    ) -> napi::Result<()> {
        if let Some(store) = &mut self.store {
            store
                .acknowledge(&session, &room, &ids)
                .map_err(native_error)?;
        }
        Ok(())
    }

    #[napi]
    pub fn forget(
        &self,
        session: Option<String>,
        room: Option<String>,
        message: Option<String>,
    ) -> napi::Result<()> {
        if let Some(store) = &self.store {
            store
                .forget(session.as_deref(), room.as_deref(), message.as_deref())
                .map_err(native_error)?;
        }
        Ok(())
    }

    #[napi]
    pub fn probe(&mut self) -> napi::Result<()> {
        store_live(self.store.as_mut())?
            .probe()
            .map_err(native_error)
    }

    #[napi]
    pub fn close(&mut self) {
        self.store = None;
    }
}

fn store_live<T>(store: Option<T>) -> napi::Result<T> {
    store.ok_or_else(|| napi::Error::from_reason("Pending delivery store is closed"))
}

fn native_error(error: Error) -> napi::Error {
    napi::Error::from_reason(error.to_string())
}

fn parse_state(value: &str) -> napi::Result<State> {
    State::parse(value).ok_or_else(|| napi::Error::from_reason("Unknown pending delivery state"))
}

impl From<Receipt> for OfficePendingReceipt {
    fn from(entry: Receipt) -> Self {
        Self {
            id: entry.id,
            session_id: entry.session_id,
            room_id: entry.room_id,
            message_id: entry.message_id,
            passive: entry.passive,
            at: entry.at,
            state: entry.state.as_str().to_owned(),
        }
    }
}

impl TryFrom<OfficePendingReceipt> for Receipt {
    type Error = napi::Error;

    fn try_from(entry: OfficePendingReceipt) -> napi::Result<Self> {
        Ok(Self {
            id: entry.id,
            session_id: entry.session_id,
            room_id: entry.room_id,
            message_id: entry.message_id,
            passive: entry.passive,
            at: entry.at,
            state: parse_state(&entry.state)?,
        })
    }
}
