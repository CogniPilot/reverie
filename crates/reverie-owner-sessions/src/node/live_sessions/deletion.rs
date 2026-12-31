//! Keep the selected registration and its terminal stop together until claim.
mod publication;
mod request;
use super::{OfficeLiveSessions, OfficeSessionCleanup};
use crate::node::session_terminal::{OfficeSessionStop, OfficeSessionTerminal};
use napi_derive::napi;
pub(super) use publication::Publication;
pub use request::{
    OfficeDeletionDispatch, OfficeDeletionInput, OfficeDeletionReview, OfficeDeletionTicket,
    OfficeSavedDeletion,
};
use reverie_core::live_sessions::deletion::{DeletionIntent, SelectedDeletion};

#[napi(string_enum = "kebab-case")]
pub enum OfficeDeletionIntent {
    Delete,
    Detach,
    BulkDelete,
    ReplaceEmployee,
}

impl From<OfficeDeletionIntent> for DeletionIntent {
    fn from(intent: OfficeDeletionIntent) -> Self {
        match intent {
            OfficeDeletionIntent::Delete => Self::Delete,
            OfficeDeletionIntent::Detach => Self::Detach,
            OfficeDeletionIntent::BulkDelete => Self::BulkDelete,
            OfficeDeletionIntent::ReplaceEmployee => Self::ReplaceEmployee,
        }
    }
}

#[napi]
pub struct OfficeSelectedDeletion(Option<SelectedDeletion>, Option<Publication>);

#[napi(object, object_from_js = false)]
pub struct OfficeDeletionSelection {
    pub selected: OfficeSelectedDeletion,
    pub killing: bool,
}

impl OfficeDeletionSelection {
    fn new(selection: SelectedDeletion, proof: Option<Publication>) -> Self {
        Self {
            killing: selection.intent().killing(),
            selected: OfficeSelectedDeletion(Some(selection), proof),
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeClaimedDeletion {
    pub cleanup: OfficeSessionCleanup,
    pub stop: OfficeSessionStop,
    pub killing: bool,
    pub reason: String,
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn select_deletion(
        &self,
        terminal: &OfficeSessionTerminal,
        intent: OfficeDeletionIntent,
        multiplexed: bool,
    ) -> Option<OfficeDeletionSelection> {
        let selection = self.0.select_deletion(
            &terminal.subject,
            &terminal.terminal,
            intent.into(),
            multiplexed,
        )?;
        Some(OfficeDeletionSelection::new(selection, None))
    }

    #[napi]
    pub fn claim_deletion(
        &mut self,
        selected: &mut OfficeSelectedDeletion,
        terminal: &OfficeSessionTerminal,
        admitted: bool,
    ) -> Option<OfficeClaimedDeletion> {
        let selection = selected.0.take()?;
        if !admitted {
            return None;
        }
        let intent = selection.intent();
        let publication = selected.1.take();
        let acquire = || selection.claim(&mut self.0, &terminal.terminal);
        let (claim, stop) = match &publication {
            Some(proof) => proof.claim(acquire)?,
            None => acquire()?,
        };
        Some(OfficeClaimedDeletion {
            cleanup: OfficeSessionCleanup { claim, publication },
            stop: OfficeSessionStop::from(stop),
            killing: intent.killing(),
            reason: intent.reason().into(),
        })
    }
}
