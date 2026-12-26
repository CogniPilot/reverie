//! Node transport for provider turn outcomes.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::pane_turn;

#[napi(object)]
pub struct OfficePaneTurn {
    pub prompt: Utf16String,
    pub errors: Vec<String>,
    pub acted: bool,
    pub error_rows: Vec<Utf16String>,
}

#[napi]
pub fn office_pane_turns(screen: Option<Utf16String>, glyph: Utf16String) -> Vec<OfficePaneTurn> {
    let Some(screen) = screen else {
        return Vec::new();
    };
    pane_turn::pane_turns(&screen, &glyph)
        .into_iter()
        .map(|turn| OfficePaneTurn {
            prompt: turn.prompt.into(),
            errors: turn
                .errors
                .into_iter()
                .map(|kind| kind.code().to_owned())
                .collect(),
            acted: turn.acted,
            error_rows: turn.error_rows.into_iter().map(Into::into).collect(),
        })
        .collect()
}

#[napi]
pub fn office_pane_account_refusal(text: Utf16String) -> Option<&'static str> {
    pane_turn::account_refusal(&text)
}

#[napi]
pub fn office_pane_failed_at_once(acted: bool, has_errors: bool) -> bool {
    pane_turn::failed_at_once(acted, has_errors)
}
