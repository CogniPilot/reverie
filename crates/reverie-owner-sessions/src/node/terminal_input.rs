//! Node transport for the console's terminal input intent. The keys themselves are tmux effects
//! of the terminal owner behind the front.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_terminal::input::mux;

#[napi(object)]
pub struct OfficeMuxIntent {
    pub text: Utf16String,
    pub enter: bool,
}

#[napi]
pub fn office_mux_input_intent(
    input: Utf16String,
    opencode: bool,
    idle_only: bool,
    gated: bool,
) -> Option<OfficeMuxIntent> {
    let intent = mux::prepare(&input, opencode, idle_only, gated)?;
    Some(OfficeMuxIntent {
        text: intent.text.into(),
        enter: intent.enter,
    })
}
