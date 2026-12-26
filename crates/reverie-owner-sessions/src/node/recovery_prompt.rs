//! Paired Office adapter for native recovery delivery.
use std::sync::Arc;

use napi::{
    Error, Result, Status,
    bindgen_prelude::{Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::recovery_prompt::{self, Composer, Effect, Evidence, Failure};

#[napi(object, object_to_js = false)]
pub struct OfficeRecoveryComposer {
    pub contents: Utf16String,
    pub working: bool,
    pub dialog_open: bool,
}

impl From<OfficeRecoveryComposer> for Composer {
    fn from(value: OfficeRecoveryComposer) -> Self {
        Self {
            contents: value.contents.to_vec(),
            working: value.working,
            dialog_open: value.dialog_open,
        }
    }
}

#[napi]
pub fn office_recovery_composer_ready(
    composer: OfficeRecoveryComposer,
    marker: Utf16String,
) -> bool {
    Composer::from(composer).ready(&marker)
}

#[napi(object, object_from_js = false)]
pub struct OfficeRecoveryEffect {
    pub action: &'static str,
    pub text: Option<Utf16String>,
    pub check_admission: Option<bool>,
    pub delay_ms: Option<u32>,
}

impl From<Effect> for OfficeRecoveryEffect {
    fn from(effect: Effect) -> Self {
        let mut command = Self {
            action: "observe-composer",
            text: None,
            check_admission: None,
            delay_ms: None,
        };
        match effect {
            Effect::ObserveComposer => {}
            Effect::Submit(text) => {
                command.action = "submit";
                command.text = Some(text.into());
            }
            Effect::ObserveSubmission { check_admission } => {
                command.action = "observe-submission";
                command.check_admission = Some(check_admission);
            }
            Effect::Sleep(delay_ms) => {
                command.action = "sleep";
                command.delay_ms = Some(delay_ms);
            }
        }
        command
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeRecoveryEvidence {
    pub kind: String,
    pub composer: Option<OfficeRecoveryComposer>,
}

impl TryFrom<OfficeRecoveryEvidence> for Evidence {
    type Error = Error;

    fn try_from(value: OfficeRecoveryEvidence) -> Result<Self> {
        Ok(match (value.kind.as_str(), value.composer) {
            ("unavailable", None) => Self::Unavailable,
            ("composer", Some(composer)) => Self::Composer(composer.into()),
            ("accepted", None) => Self::Accepted,
            ("refused", None) => Self::Refused,
            ("pending", None) => Self::Pending,
            ("submitted", None) => Self::Submitted,
            ("unconfirmed", None) => Self::Unconfirmed,
            ("elapsed", None) => Self::Elapsed,
            _ => return Err(Error::from_reason("Invalid recovery instruction evidence")),
        })
    }
}

type InstalledEffects = ThreadsafeFunction<
    OfficeRecoveryEffect,
    Promise<OfficeRecoveryEvidence>,
    OfficeRecoveryEffect,
    Status,
    false,
>;

#[napi]
pub async fn office_deliver_recovery_prompt(
    prompt: Utf16String,
    wait_for_marker: Option<Utf16String>,
    effects: InstalledEffects,
) -> Result<()> {
    let effects = Arc::new(effects);
    recovery_prompt::deliver(&prompt, wait_for_marker.as_deref(), |effect| {
        let effects = effects.clone();
        async move {
            let reply = effects.call_async_catch(effect.into()).await?.await?;
            reply.try_into()
        }
    })
    .await
    .map_err(recovery_error)
}

fn recovery_error(error: Failure<Error>) -> Error {
    let message = match error {
        Failure::Driver(error) => return error,
        Failure::Canceled => "Recovery instruction canceled",
        Failure::ComposerNotReady => "Recovery expert composer did not become ready",
        Failure::WriteRefused => "Recovery instruction could not be typed",
        Failure::SubmissionUnconfirmed => "Recovery instruction submission was not confirmed",
        Failure::WrongEvidence => "Unexpected recovery instruction evidence",
    };
    Error::from_reason(message)
}
