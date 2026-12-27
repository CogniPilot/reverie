//! The console supplies the authenticated user, decoded query and transport.
//! Each live choice is spent once on the original native registration.
use super::{OfficeDeletionSelection, OfficeLiveSessions, OfficeSessionTerminal};
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_application::office_sessions::deletion::{Endpoint, review};
use reverie_core::live_sessions::{
    SessionAccess,
    deletion::{Disposition, ReviewedDeletion},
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
pub struct OfficeDetachedAccess(SessionAccess);

#[napi]
impl OfficeDetachedAccess {
    #[napi]
    pub fn allows(&self, owner: Option<Utf16String>) -> bool {
        self.0.allows(owner.as_deref())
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
    Detached {
        id: Utf16String,
        access: OfficeDetachedAccess,
    },
    Live {
        ticket: OfficeDeletionTicket,
    },
    Bulk {
        tickets: Vec<OfficeDeletionTicket>,
    },
}

impl OfficeDeletionInput {
    fn review(self, live: &OfficeLiveSessions, endpoint: Endpoint) -> OfficeDeletionReview {
        let access = SessionAccess::for_user(self.multi_user, self.admin, self.username.to_vec());
        match review(&live.0, access, endpoint, &self.query, self.body.as_deref()) {
            None => OfficeDeletionReview::Invalid,
            Some(Disposition::Absent) => OfficeDeletionReview::Absent,
            Some(Disposition::Busy) => OfficeDeletionReview::Busy,
            Some(Disposition::Detached { id, access }) => OfficeDeletionReview::Detached {
                id: id.into(),
                access: OfficeDetachedAccess(access),
            },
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
    pub fn review_deletion(
        &self,
        id: Utf16String,
        input: OfficeDeletionInput,
    ) -> OfficeDeletionReview {
        input.review(self, Endpoint::Single(id.to_vec()))
    }

    #[napi]
    pub fn review_bulk_deletion(&self, input: OfficeDeletionInput) -> OfficeDeletionReview {
        input.review(self, Endpoint::Bulk)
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
