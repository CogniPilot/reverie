//! Keep the selected registration and its terminal stop together until claim.
mod request;
use super::{OfficeLiveSessions, OfficeSessionCleanup};
use crate::node::session_terminal::{OfficeSessionStop, OfficeSessionTerminal};
use napi::{Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction};
use napi_derive::napi;
pub use request::{
    OfficeDeletionInput, OfficeDeletionReview, OfficeDeletionTicket, OfficeSavedDeletion,
};
use reverie_application::office_sessions::deletion::remove_selected;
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
pub struct OfficeSelectedDeletion(Option<SelectedDeletion>);

#[napi(object, object_from_js = false)]
pub struct OfficeDeletionSelection {
    pub selected: OfficeSelectedDeletion,
    pub killing: bool,
}

impl From<SelectedDeletion> for OfficeDeletionSelection {
    fn from(selection: SelectedDeletion) -> Self {
        Self {
            killing: selection.intent().killing(),
            selected: OfficeSelectedDeletion(Some(selection)),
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
        Some(selection.into())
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
        let (claim, stop) = selection.claim(&mut self.0, &terminal.terminal)?;
        Some(OfficeClaimedDeletion {
            cleanup: OfficeSessionCleanup { claim },
            stop: OfficeSessionStop::from(stop),
            killing: intent.killing(),
            reason: intent.reason().into(),
        })
    }
}

type Delete = ThreadsafeFunction<u32, Promise<bool>, u32, Status, false>;

#[napi]
pub async fn office_delete_selected(count: u32, delete: Delete) -> Result<u32> {
    let delete = &delete;
    remove_selected(count, |index| async move {
        delete.call_async_catch(index).await?.await
    })
    .await
}
