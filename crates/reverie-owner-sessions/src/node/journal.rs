//! Adapt observations from the Office chat reader to native citation policy.
use napi::bindgen_prelude::Function;
use napi_derive::napi;
use reverie_store::employee_journal;

#[napi]
pub fn office_journal_draft(encoded: String) -> Option<String> {
    employee_journal::validate_draft(&encoded)
        .err()
        .map(str::to_owned)
}

#[napi]
pub struct OfficeEmployeeJournal {
    store: Option<employee_journal::Journal>,
}

#[napi]
impl OfficeEmployeeJournal {
    #[napi(factory)]
    pub fn open(file: String) -> napi::Result<Self> {
        let store =
            employee_journal::Journal::open(std::path::Path::new(&file)).map_err(store_error)?;
        Ok(Self { store: Some(store) })
    }

    #[napi]
    pub fn close(&mut self) {
        self.store = None;
    }

    #[napi]
    pub fn save(
        &self,
        wire: String,
        read: Function<'_, String, Option<String>>,
    ) -> napi::Result<String> {
        let request = serde_json::from_str(&wire).map_err(store_error)?;
        let response = self
            .store()?
            .save(request, |room, id| observe(&read, room, id))
            .map_err(store_error)?;
        serde_json::to_string(&response).map_err(store_error)
    }

    #[napi]
    pub fn import_legacy(&self, wire: String) -> napi::Result<String> {
        let request = serde_json::from_str(&wire).map_err(store_error)?;
        let response = self.store()?.import_legacy(request).map_err(store_error)?;
        serde_json::to_string(&response).map_err(store_error)
    }

    #[napi]
    pub fn read(
        &self,
        wire: String,
        read: Function<'_, String, Option<String>>,
    ) -> napi::Result<String> {
        let request = serde_json::from_str(&wire).map_err(store_error)?;
        match self
            .store()?
            .read(request, |room, id| observe(&read, room, id))
        {
            Ok(response) => Ok(response),
            Err(employee_journal::Error::InvalidRead(message)) => Ok(
                serde_json::json!({ "status": 400, "message": message, "code": "JOURNAL_INVALID" })
                    .to_string(),
            ),
            Err(error) => Err(store_error(error)),
        }
    }
}

impl OfficeEmployeeJournal {
    fn store(&self) -> napi::Result<&employee_journal::Journal> {
        self.store
            .as_ref()
            .ok_or_else(|| napi::Error::from_reason("The employee journal is closed"))
    }
}

fn store_error(error: impl std::fmt::Display) -> napi::Error {
    napi::Error::from_reason(error.to_string())
}

fn observe(
    read: &Function<'_, String, Option<String>>,
    room: &str,
    id: &str,
) -> Result<Option<employee_journal::VisibleMessage>, employee_journal::Error> {
    let target = serde_json::to_string(&[room, id])?;
    let message = read
        .call(target)
        .map_err(|_| employee_journal::Error::InvalidObservation)?;
    message
        .as_deref()
        .map(employee_journal::decode_observation)
        .transpose()
}
