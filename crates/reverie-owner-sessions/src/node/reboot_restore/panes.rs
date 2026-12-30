//! Bridge the exact pane observations to both conflict screening and launch admission.
use super::{OfficeRebootRejection, parse_protocol};
use napi::{
    Error, Result,
    bindgen_prelude::{Function, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::reboot_panes::{
    ObservationError, PaneSnapshot, Registration,
};
use reverie_contracts::reboot_restore::LiveSessions;
use reverie_store::main_state::SessionFragments;

#[napi(object, object_to_js = false)]
pub struct OfficeRebootRegistration {
    pub id: Utf16String,
    pub reported: Option<Utf16String>,
    pub selected: Option<Utf16String>,
}

#[napi]
pub struct OfficeRebootPaneSnapshot(PaneSnapshot);

impl OfficeRebootPaneSnapshot {
    pub(crate) fn capture(store: &SessionFragments, panes: Vec<OfficeRebootRegistration>) -> Self {
        let registrations = panes
            .into_iter()
            .map(|pane| Registration {
                id: pane.id.to_vec(),
                reported: pane.reported.map(|value| value.to_vec()),
                selected: pane.selected.map(|value| value.to_vec()),
            })
            .collect();
        Self(PaneSnapshot::capture(store, registrations))
    }
}

#[napi]
impl OfficeRebootPaneSnapshot {
    #[napi]
    pub fn observe(
        &self,
        protocol: Function<'_, Utf16String, String>,
    ) -> Result<OfficeRebootLivePanes> {
        self.0
            .observe(|mode| parse_protocol(&protocol.call(mode.into())?))
            .map(OfficeRebootLivePanes)
            .map_err(|error| match error {
                ObservationError::InvalidRecord => {
                    Error::from_reason("Cannot confirm the saved conversation of a live session")
                }
                ObservationError::Lookup(error) => error,
            })
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeRestoreOfferIdentity {
    pub session_id: Utf16String,
    pub resume_conversation_id: Utf16String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeRebootScreen {
    pub accepted: Vec<u32>,
    pub skipped: Vec<OfficeRebootRejection>,
}

#[napi]
pub struct OfficeRebootLivePanes(pub(super) LiveSessions);

#[napi]
impl OfficeRebootLivePanes {
    #[napi]
    pub fn screen(&self, offers: Vec<OfficeRestoreOfferIdentity>) -> OfficeRebootScreen {
        let mut result = OfficeRebootScreen {
            accepted: Vec::new(),
            skipped: Vec::new(),
        };
        for (index, offer) in offers.into_iter().enumerate() {
            if self
                .0
                .conflicts(&offer.session_id, &offer.resume_conversation_id)
            {
                result.skipped.push(OfficeRebootRejection {
                    session_id: offer.session_id,
                    reason: "already-live",
                });
            } else {
                result.accepted.push(index as u32);
            }
        }
        result
    }
}
