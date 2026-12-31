//! Cache projections only beside the registry that owns their identities.
use super::OfficeLiveSessions;
use crate::node::queue_owned;
use crate::node::session_response::codex::ReadCodexRollout;
use napi::{
    Env, Error, Result,
    bindgen_prelude::{PromiseRaw, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::codex_selection::CodexRollouts;
use reverie_contracts::session_read::SessionList;
use reverie_core::live_sessions::{
    ResponseObservation, SessionAccess, SessionCaller, SessionGrant, SessionListRead,
    SessionRequest, SessionResponse,
};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const LIST_TTL: Duration = Duration::from_secs(1);

#[napi(object, object_to_js = false)]
pub struct OfficeSessionCaller {
    pub username: Utf16String,
    pub multi_user: bool,
    pub admin: bool,
}

impl OfficeSessionCaller {
    pub(super) fn access(self) -> SessionAccess {
        SessionAccess::for_user(self.multi_user, self.admin, self.username.to_vec())
    }
}

impl From<OfficeSessionCaller> for SessionCaller {
    fn from(caller: OfficeSessionCaller) -> Self {
        Self {
            username: caller.username.to_vec(),
            multi_user: caller.multi_user,
            admin: caller.admin,
        }
    }
}

/// Apply the live session ownership rule to a resource outside the registry.
/// The route has already authenticated the caller and resolved the resource.
#[napi]
pub fn office_allows_owned(caller: OfficeSessionCaller, owner: Option<Utf16String>) -> bool {
    caller.access().allows(owner.as_deref())
}

#[napi]
pub struct OfficeSessionRead(SessionRequest);

#[napi]
impl OfficeSessionRead {
    #[napi(getter)]
    pub fn slot(&self) -> u32 {
        self.0.slot()
    }
}

#[napi]
pub struct OfficeSessionResponse(SessionResponse);

#[napi]
impl OfficeSessionResponse {
    #[napi(getter)]
    pub fn slot(&self) -> u32 {
        self.0.slot()
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeResponseObservation {
    pub id: Utf16String,
    pub owner: Option<Utf16String>,
    pub mode: Utf16String,
    pub working_dir: Option<Utf16String>,
    pub submitted: Option<f64>,
    pub resume_id: Option<Utf16String>,
}

#[derive(Default)]
pub(super) struct ReadState {
    list: ListState,
    rollouts: Arc<CodexRollouts>,
}

#[derive(Default)]
enum ListState {
    #[default]
    Empty,
    Observing(Arc<()>),
    Ready(Instant, SessionList),
}

struct Observation {
    ticket: Arc<()>,
    original: SessionListRead,
    access: SessionAccess,
}

#[napi]
pub struct OfficeListObservation(Option<Observation>);

#[napi(
    discriminant = "kind",
    discriminant_case = "lowercase",
    object_from_js = false
)]
pub enum OfficeListRequest {
    Cached {
        json: String,
    },
    Observe {
        slots: Vec<u32>,
        observation: OfficeListObservation,
    },
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn select_session_request(
        &self,
        id: Utf16String,
        caller: OfficeSessionCaller,
    ) -> Option<OfficeSessionRead> {
        self.0
            .select_request(id.to_vec(), caller.into())
            .map(OfficeSessionRead)
    }

    #[napi]
    pub fn session_request_current(
        &self,
        read: &mut OfficeSessionRead,
        caller: OfficeSessionCaller,
        id: Utf16String,
        write: bool,
        owner: Option<Utf16String>,
    ) -> bool {
        match read
            .0
            .review(&self.0, &caller.into(), &id, owner.as_deref())
        {
            SessionGrant::ReadWrite => true,
            SessionGrant::ReadOnly => !write,
            SessionGrant::Revoked => false,
        }
    }

    #[napi]
    pub fn wait_registration(&mut self, read: &OfficeSessionRead) -> Option<u32> {
        self.0
            .wait_registration(&read.0)
            .map(std::num::NonZeroU32::get)
    }

    #[napi]
    pub fn select_response(
        &self,
        id: Utf16String,
        caller: OfficeSessionCaller,
    ) -> Option<OfficeSessionResponse> {
        self.0
            .select_response(id.to_vec(), caller.into())
            .map(OfficeSessionResponse)
    }

    #[napi]
    pub fn response_current(
        &self,
        read: &mut OfficeSessionResponse,
        caller: OfficeSessionCaller,
        row: OfficeResponseObservation,
    ) -> bool {
        read.0.review(
            &self.0,
            &caller.into(),
            &row.id,
            row.owner.as_deref(),
            ResponseObservation {
                mode: row.mode.to_vec(),
                working_dir: row.working_dir.map(|dir| dir.to_vec()),
                submitted: row.submitted,
                resume_id: row.resume_id.map(|id| id.to_vec()),
            },
        )
    }

    #[napi]
    pub fn known_claude_response(
        &mut self,
        read: &OfficeSessionResponse,
        projects: String,
    ) -> Option<String> {
        let submitted = read.0.original(&self.0)?.1.submitted?;
        self.0
            .response_pins(&read.0)?
            .claude
            .known(Path::new(&projects), submitted)
    }

    #[napi]
    pub fn remember_claude_response(
        &mut self,
        read: &OfficeSessionResponse,
        projects: String,
        conversation: String,
    ) -> bool {
        let Some(submitted) = read.0.original(&self.0).and_then(|(_, row)| row.submitted) else {
            return false;
        };
        let Some(pins) = self.0.response_pins(&read.0) else {
            return false;
        };
        pins.claude
            .remember(Path::new(&projects), submitted, conversation);
        true
    }

    #[napi]
    pub fn read_codex_response<'env>(
        &mut self,
        env: &'env Env,
        read: &OfficeSessionResponse,
        home: String,
        sibling_submits: Vec<f64>,
        full: bool,
    ) -> Result<PromiseRaw<'env, Option<String>>> {
        let changed = || Error::from_reason("Session changed during transcript selection");
        let original = read.0.original(&self.0).ok_or_else(changed)?;
        let pins = self.0.response_pins(&read.0).ok_or_else(changed)?;
        queue_owned(
            env,
            ReadCodexRollout::select(
                self.3.rollouts.clone(),
                pins.codex.clone(),
                original,
                home,
                sibling_submits,
                full,
            )?,
        )
    }

    #[napi]
    pub fn clear_session_list(&mut self) {
        self.3.list = ListState::Empty;
    }

    #[napi]
    pub fn select_session_list(
        &mut self,
        caller: OfficeSessionCaller,
    ) -> Result<OfficeListRequest> {
        let access = caller.access();
        if let ListState::Ready(captured, list) = &self.3.list
            && captured.elapsed() < LIST_TTL
            && let Some(json) = list.array(&self.0, &access)
        {
            return Ok(OfficeListRequest::Cached { json });
        }
        let original = self
            .0
            .read_list()
            .ok_or_else(|| Error::from_reason("Live session list is incomplete"))?;
        let slots = original.slots().collect();
        let ticket = Arc::new(());
        self.3.list = ListState::Observing(Arc::clone(&ticket));
        let observation = OfficeListObservation(Some(Observation {
            ticket,
            original,
            access,
        }));
        Ok(OfficeListRequest::Observe { slots, observation })
    }

    #[napi]
    pub fn publish_session_list(
        &mut self,
        selection: &mut OfficeListObservation,
        rows: String,
    ) -> Option<String> {
        let selected = selection.0.as_ref()?;
        if !matches!(&self.3.list, ListState::Observing(ticket) if Arc::ptr_eq(&selected.ticket, ticket))
        {
            return None;
        }
        let selected = selection.0.take()?;
        self.clear_session_list();
        let list = SessionList::from_observations(&rows, selected.original, &self.0)?;
        let json = list.array(&self.0, &selected.access)?;
        self.3.list = ListState::Ready(Instant::now(), list);
        Some(json)
    }
}
