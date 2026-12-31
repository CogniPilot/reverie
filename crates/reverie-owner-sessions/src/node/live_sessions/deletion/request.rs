//! The console supplies the authenticated user, decoded query and transport.
//! Each choice is spent once on the original live registration or saved row.
use super::{
    OfficeDeletionSelection, OfficeLiveSessions, OfficeSessionTerminal,
    publication::{Captured, Publication},
};
use crate::node::main_state::OfficeStateSessions;
use napi::{
    Env, Error, Result, Status,
    bindgen_prelude::{ClassInstance, Function, Promise, PromiseRaw, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_application::office_sessions::deletion::{Dispatch, Endpoint, Review, review};
use reverie_core::live_sessions::{
    SessionAccess,
    deletion::{DeletionIntent, ReviewedDeletion},
};
use reverie_store::main_state::{DetachedRetirement, SavedDeletion};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

#[napi(object, object_to_js = false)]
pub struct OfficeDeletionInput {
    pub username: Utf16String,
    pub multi_user: bool,
    pub admin: bool,
    pub query: String,
    pub body: Option<String>,
}

#[napi]
pub struct OfficeSavedDeletion {
    id: Vec<u16>,
    selected: Option<SavedDeletion>,
    receipt: Weak<Cell<Option<DetachedRetirement>>>,
}

#[napi]
impl OfficeSavedDeletion {
    #[napi(getter)]
    pub fn id(&self) -> Utf16String {
        self.id.clone().into()
    }
}

#[napi]
pub struct OfficeDeletionTicket {
    id: Vec<u16>,
    intent: DeletionIntent,
    selected: Option<(ReviewedDeletion, Publication)>,
}

impl OfficeDeletionTicket {
    pub(super) fn new(row: ReviewedDeletion, proof: Publication) -> Self {
        Self {
            id: row.id().to_vec(),
            intent: row.intent(),
            selected: Some((row, proof)),
        }
    }
}

#[napi]
impl OfficeDeletionTicket {
    #[napi(getter)]
    pub fn id(&self) -> Utf16String {
        self.id.clone().into()
    }

    #[napi(getter)]
    pub fn killing(&self) -> bool {
        self.intent.killing()
    }

    #[napi(getter)]
    pub fn reason(&self) -> &'static str {
        self.intent.reason()
    }
}

pub(super) type Delete = ThreadsafeFunction<(), Promise<bool>, (), Status, false>;

#[napi]
pub struct OfficeDeletionReview(Cell<Option<Review>>);

#[napi]
pub struct OfficeDeletionDispatch(Option<Dispatch<Captured>>);

fn spent() -> Error {
    Error::from_reason("Session deletion has already been dispatched")
}

/// The writer may synchronously retire this exact selection once. Only that
/// native operation can produce a receipt. A callback retained after it
/// returns or throws cannot use the ticket to retire a row later.
fn retire_saved(
    selected: SavedDeletion,
    retire: &Function<'_, OfficeSavedDeletion, ()>,
) -> Result<DetachedRetirement> {
    let receipt = Rc::new(Cell::new(None));
    retire.call(OfficeSavedDeletion {
        id: selected.id().to_vec(),
        selected: Some(selected),
        receipt: Rc::downgrade(&receipt),
    })?;
    Ok(receipt.take().unwrap_or(DetachedRetirement::Changed))
}

#[napi]
impl OfficeDeletionReview {
    #[napi]
    pub fn dispatch(
        &self,
        capture: Function<'_, OfficeDeletionTicket, Delete>,
        retire: Function<'_, OfficeSavedDeletion, ()>,
        announce: Function<'_, Utf16String, ()>,
    ) -> Result<OfficeDeletionDispatch> {
        let review = self.0.take().ok_or_else(spent)?;
        let dispatch = review.dispatch(
            |row| Captured::select(&capture, row),
            |row| retire_saved(row, &retire),
            |id| announce.call(id.into()),
        )?;
        Ok(OfficeDeletionDispatch(Some(dispatch)))
    }
}

#[napi]
impl OfficeDeletionDispatch {
    #[napi]
    pub fn finish<'env>(&mut self, env: &'env Env) -> Result<PromiseRaw<'env, String>> {
        let dispatch = self.0.take().ok_or_else(spent)?;
        env.spawn_future(dispatch.finish(Captured::run))
    }
}

impl OfficeDeletionInput {
    fn review(
        self,
        live: &OfficeLiveSessions,
        endpoint: Endpoint,
        saved: Option<&OfficeStateSessions>,
    ) -> OfficeDeletionReview {
        let access = SessionAccess::for_user(self.multi_user, self.admin, self.username.to_vec());
        let decision = review(
            &live.0,
            access,
            endpoint,
            &self.query,
            self.body.as_deref(),
            |request| Some(saved?.select_detached_record(request)),
        );
        OfficeDeletionReview(Cell::new(Some(decision)))
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn review_session_deletion(
        &self,
        id: Utf16String,
        input: OfficeDeletionInput,
        saved: &OfficeStateSessions,
    ) -> OfficeDeletionReview {
        input.review(self, Endpoint::Single(id.to_vec()), Some(saved))
    }

    #[napi]
    pub fn review_bulk_deletion(&self, input: OfficeDeletionInput) -> OfficeDeletionReview {
        input.review(self, Endpoint::Bulk, None)
    }

    #[napi]
    pub fn retire_saved_deletion(
        &self,
        ticket: &mut OfficeSavedDeletion,
        mut saved: ClassInstance<'_, OfficeStateSessions>,
    ) -> Result<&'static str> {
        let (Some(selected), Some(receipt)) = (ticket.selected.take(), ticket.receipt.upgrade())
        else {
            return Ok("changed");
        };
        let retired = saved.retire_selected_record(&self.0, selected)?;
        let status = match retired {
            DetachedRetirement::Absent => "absent",
            DetachedRetirement::Held => "held",
            DetachedRetirement::Changed => "changed",
            DetachedRetirement::Preserved => "preserved",
            DetachedRetirement::Removed => "removed",
        };
        receipt.set(Some(retired));
        Ok(status)
    }

    #[napi]
    pub fn bind_deletion(
        &self,
        ticket: &mut OfficeDeletionTicket,
        terminal: &OfficeSessionTerminal,
        multiplexed: bool,
    ) -> Option<OfficeDeletionSelection> {
        let (ticket, proof) = ticket.selected.take()?;
        let row = ticket.bind(&self.0, &terminal.subject, &terminal.terminal, multiplexed)?;
        Some(OfficeDeletionSelection::new(row, Some(proof)))
    }
}
