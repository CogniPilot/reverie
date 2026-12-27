//! The console supplies the authenticated user, decoded query and transport.
//! Each choice is spent once on the original live registration or saved row.
use super::{OfficeDeletionSelection, OfficeLiveSessions, OfficeSessionTerminal};
use crate::node::main_state::OfficeStateSessions;
use napi::{
    Error, Result,
    bindgen_prelude::{ClassInstance, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::deletion::{Endpoint, review};
use reverie_core::live_sessions::{
    SessionAccess,
    deletion::{Disposition, ReviewedDeletion},
};
use reverie_store::main_state::SavedDeletion;

#[napi(object, object_to_js = false)]
pub struct OfficeDeletionInput {
    pub username: Utf16String,
    pub multi_user: bool,
    pub admin: bool,
    pub query: String,
    pub body: Option<String>,
}

#[napi]
pub struct OfficeSavedDeletion(Option<SavedDeletion>);

#[napi]
impl OfficeSavedDeletion {
    #[napi(getter)]
    pub fn id(&self) -> Result<Utf16String> {
        self.0
            .as_ref()
            .map(|ticket| ticket.id().to_vec().into())
            .ok_or_else(|| {
                Error::from_reason("The saved session deletion has already been selected")
            })
    }
}

#[napi]
pub struct OfficeDeletionTicket(Option<ReviewedDeletion>);

impl OfficeDeletionTicket {
    fn unspent(&self) -> Result<&ReviewedDeletion> {
        self.0
            .as_ref()
            .ok_or_else(|| Error::from_reason("The session deletion has already been selected"))
    }
}

#[napi]
impl OfficeDeletionTicket {
    #[napi(getter)]
    pub fn id(&self) -> Result<Utf16String> {
        Ok(self.unspent()?.id().to_vec().into())
    }

    #[napi(getter)]
    pub fn killing(&self) -> Result<bool> {
        Ok(self.unspent()?.intent().killing())
    }

    #[napi(getter)]
    pub fn reason(&self) -> Result<&'static str> {
        Ok(self.unspent()?.intent().reason())
    }
}

#[napi(
    discriminant = "kind",
    discriminant_case = "lowercase",
    object_from_js = false
)]
pub enum OfficeDeletionReview {
    Invalid,
    Absent,
    Busy,
    Detached { ticket: OfficeSavedDeletion },
    Live { ticket: OfficeDeletionTicket },
    Bulk { tickets: Vec<OfficeDeletionTicket> },
}

impl OfficeDeletionInput {
    fn review(
        self,
        live: &OfficeLiveSessions,
        endpoint: Endpoint,
        saved: Option<&OfficeStateSessions>,
    ) -> OfficeDeletionReview {
        let access = SessionAccess::for_user(self.multi_user, self.admin, self.username.to_vec());
        match review(&live.0, access, endpoint, &self.query, self.body.as_deref()) {
            None => OfficeDeletionReview::Invalid,
            Some(Disposition::Absent) => OfficeDeletionReview::Absent,
            Some(Disposition::Busy) => OfficeDeletionReview::Busy,
            Some(Disposition::Detached(request)) => {
                let Some(saved) = saved else {
                    return OfficeDeletionReview::Invalid;
                };
                OfficeDeletionReview::Detached {
                    ticket: OfficeSavedDeletion(Some(saved.select_detached_record(request))),
                }
            }
            Some(Disposition::Live(selected)) => OfficeDeletionReview::Live {
                ticket: OfficeDeletionTicket(Some(selected)),
            },
            Some(Disposition::Bulk(selected)) => OfficeDeletionReview::Bulk {
                tickets: selected
                    .into_iter()
                    .map(|item| OfficeDeletionTicket(Some(item)))
                    .collect(),
            },
        }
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
        let Some(selected) = ticket.0.take() else {
            return Ok("changed");
        };
        saved.retire_selected_record(&self.0, selected)
    }

    #[napi]
    pub fn bind_deletion(
        &self,
        ticket: &mut OfficeDeletionTicket,
        terminal: &OfficeSessionTerminal,
        multiplexed: bool,
    ) -> Option<OfficeDeletionSelection> {
        ticket
            .0
            .take()?
            .bind(&self.0, &terminal.subject, &terminal.terminal, multiplexed)
            .map(Into::into)
    }
}
