//! Node transport for the shared notice journal.
use napi::bindgen_prelude::{Function, Utf16String};
use napi::{Error, Result};
use napi_derive::napi;
use reverie_store::{
    StoreError, StoreFault,
    chat_notice::{Journal, Recipient, Record},
};
use std::{cell::RefCell, path::Path};

#[napi]
pub struct OfficeChatNotices {
    journal: RefCell<Journal>,
}

#[napi]
impl OfficeChatNotices {
    #[napi(constructor)]
    pub fn new(file: Option<String>) -> Result<Self> {
        let journal = Journal::open(file.as_deref().map(Path::new)).map_err(refusal)?;
        Ok(Self {
            journal: RefCell::new(journal),
        })
    }

    #[napi(getter)]
    pub fn available(&self) -> bool {
        self.journal
            .try_borrow()
            .is_ok_and(|journal| journal.snapshot().is_some())
    }

    #[napi]
    pub fn for_source(
        &self,
        recipient: String,
        room: Utf16String,
        message: Utf16String,
    ) -> Result<String> {
        let recipient: Recipient = serde_json::from_str(&recipient).map_err(invalid)?;
        let journal = self.journal.try_borrow().map_err(invalid)?;
        let Some(snapshot) = journal.snapshot() else {
            return Ok("[]".into());
        };
        let records: Vec<_> = snapshot.source(&recipient, &room, &message).collect();
        serde_json::to_string(&records).map_err(invalid)
    }

    #[napi]
    pub fn commit(&self, record: String, current: Function<'_, (), bool>) -> Result<String> {
        let record: Record = serde_json::from_str(&record).map_err(invalid)?;
        let saved = self
            .journal
            .try_borrow_mut()
            .map_err(invalid)?
            .commit(record, || current.call(()).unwrap_or(false))
            .map_err(refusal)?;
        serde_json::to_string(&saved).map_err(invalid)
    }
}

fn invalid(_: impl std::fmt::Display) -> Error {
    Error::from_reason("Notice state is unavailable")
}

fn refusal(error: StoreError) -> Error {
    if error.is_uncertain() {
        Error::from_reason("Notice state could not be durably committed")
    } else if matches!(error, StoreError::Refused(StoreFault::StoreBound)) {
        Error::from_reason("Notice state is full")
    } else {
        invalid(error)
    }
}
