//! Adapt observations from the Office chat reader to native citation policy.
use super::employee::OfficeEmployeeCaller;
use napi::bindgen_prelude::{Function, Utf16String};
use napi_derive::napi;
use reverie_store::employee_journal;

#[napi(object)]
pub struct OfficeJournalReply {
    pub status: u16,
    pub body: String,
}

impl From<employee_journal::AgentReply> for OfficeJournalReply {
    fn from(reply: employee_journal::AgentReply) -> Self {
        Self {
            status: reply.status,
            body: reply.body,
        }
    }
}

#[napi]
pub struct OfficeJournalRequest {
    request: Result<employee_journal::AgentRequest, employee_journal::Refused>,
}

#[napi]
impl OfficeJournalRequest {
    #[napi]
    pub fn refusal(&self) -> napi::Result<Option<OfficeJournalReply>> {
        self.request
            .as_ref()
            .err()
            .map(|refusal| refusal.agent_reply().map(Into::into).map_err(store_error))
            .transpose()
    }
}

#[napi]
pub fn office_journal_request(wire: String) -> OfficeJournalRequest {
    OfficeJournalRequest {
        request: employee_journal::AgentRequest::decode(&wire),
    }
}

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
    pub fn agent(
        &self,
        caller: &OfficeEmployeeCaller,
        command: &OfficeJournalRequest,
        now: f64,
        read: Function<'_, String, Option<String>>,
    ) -> napi::Result<OfficeJournalReply> {
        let request = match &command.request {
            Ok(request) => request,
            Err(refused) => return refused.agent_reply().map(Into::into).map_err(store_error),
        };
        let reply = self
            .store()?
            .agent(&caller.selected, request, now as i64, |room, id| {
                raw_observation(&read, room, id)
            })
            .map_err(store_error)?;
        Ok(reply.into())
    }

    #[napi]
    pub fn agent_brief(
        &self,
        caller: &OfficeEmployeeCaller,
        command: &OfficeJournalRequest,
        name: Utf16String,
        now: f64,
        rendered_at: f64,
        resume: Function<'_, (), Option<String>>,
    ) -> napi::Result<OfficeJournalReply> {
        let request = match &command.request {
            Ok(request) => request,
            Err(refused) => return refused.agent_reply().map(Into::into).map_err(store_error),
        };
        self.store()?
            .agent_brief(
                &caller.selected,
                request,
                &name,
                now as i64,
                rendered_at as i64,
                || resume.call(()).ok().flatten(),
            )
            .map(Into::into)
            .map_err(store_error)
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
    raw_observation(read, room, id)?
        .as_deref()
        .map(employee_journal::decode_observation)
        .transpose()
}

fn raw_observation(
    read: &Function<'_, String, Option<String>>,
    room: &str,
    id: &str,
) -> Result<Option<String>, employee_journal::Error> {
    let target = serde_json::to_string(&[room, id])?;
    read.call(target)
        .map_err(|_| employee_journal::Error::InvalidObservation)
}
