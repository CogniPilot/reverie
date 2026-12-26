//! Node transport for native approval evidence.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::terminal_composer::approval::{self, Choice, Observation};

#[napi(object, object_from_js = false)]
pub struct OfficeApprovalChoice {
    pub n: u32,
    pub label: Utf16String,
}

impl From<Choice> for OfficeApprovalChoice {
    fn from(choice: Choice) -> Self {
        Self {
            n: u32::from(choice.number),
            label: choice.label.into(),
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeApprovalInspection {
    pub gone: bool,
    pub context: Option<Utf16String>,
    pub choices: Option<Vec<OfficeApprovalChoice>>,
}

#[napi]
pub fn office_approval_capture(raw: Utf16String) -> Option<Utf16String> {
    approval::normalize_capture(&raw).map(Utf16String::from)
}

#[napi]
pub fn office_approval_choices(context: Utf16String) -> Option<Vec<OfficeApprovalChoice>> {
    approval::dialog_choices(&context).map(|choices| choices.into_iter().map(Into::into).collect())
}

#[napi]
pub fn office_inspect_approval_capture(
    raw: Utf16String,
    saw_choices: bool,
) -> OfficeApprovalInspection {
    match approval::inspect(&raw, saw_choices) {
        Observation::Dialog { context, choices } => OfficeApprovalInspection {
            gone: false,
            context: Some(context.into()),
            choices: Some(choices.into_iter().map(Into::into).collect()),
        },
        observation => OfficeApprovalInspection {
            gone: matches!(observation, Observation::Gone),
            context: None,
            choices: None,
        },
    }
}
