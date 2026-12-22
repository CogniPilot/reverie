//! Translate composer observations for clients of the paired Office service.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::terminal_composer::{
    self as composer, MAX_PROMPT_UNITS, MAX_SCREEN_UNITS, PromptEvidence,
    admission::{self, LimitSurface, Refusal},
};

pub(super) fn decode(units: &[u16], limit: usize) -> Option<String> {
    if units.len() > limit {
        return None;
    }
    String::from_utf16(units).ok()
}

#[napi]
pub fn office_composer_glyph_verified(glyph: String) -> bool {
    composer::glyph_verified(&glyph)
}

#[napi]
pub fn office_composer_body(screen: Utf16String, glyph: Utf16String) -> Option<String> {
    composer::body(
        &decode(&screen, MAX_SCREEN_UNITS)?,
        &String::from_utf16(&glyph).ok()?,
    )
}

#[napi]
pub fn office_claude_background_composer(screen: Utf16String) -> bool {
    decode(&screen, MAX_SCREEN_UNITS)
        .is_some_and(|screen| composer::claude_background_composer(&screen))
}

/// The provider's live status shows a turn running, whatever its composer holds.
#[napi]
pub fn office_composer_turn_running(screen: Utf16String, glyph: Utf16String) -> bool {
    decode(&screen, MAX_SCREEN_UNITS)
        .zip(String::from_utf16(&glyph).ok())
        .is_some_and(|(screen, glyph)| composer::turn_running(&screen, &glyph))
}

#[napi]
pub fn office_composer_limit_surface(screen: Utf16String) -> Option<&'static str> {
    match admission::limit_surface(&decode(&screen, MAX_SCREEN_UNITS)?)? {
        LimitSurface::Menu => Some("menu"),
        LimitSurface::Footer => Some("footer"),
    }
}

#[napi]
pub fn office_composer_dialog_footer(
    screen: Utf16String,
    rows: Option<u32>,
) -> Option<Utf16String> {
    admission::dialog_footer(&decode(&screen, MAX_SCREEN_UNITS)?, rows).map(Into::into)
}

#[napi]
pub fn office_composer_idle_refusal(
    screen: Option<Utf16String>,
    glyph: Utf16String,
) -> Option<&'static str> {
    let screen = screen.and_then(|screen| decode(&screen, MAX_SCREEN_UNITS));
    let glyph = String::from_utf16(&glyph).unwrap_or_default();
    admission::idle_refusal(screen.as_deref(), &glyph).map(Refusal::code)
}

#[napi]
pub fn office_claude_chip_holds_prompt(
    screen: Utf16String,
    prompt: Utf16String,
    allow_opaque: bool,
) -> Option<bool> {
    composer::claude_chip_holds_prompt(
        &decode(&screen, MAX_SCREEN_UNITS)?,
        &decode(&prompt, MAX_PROMPT_UNITS)?,
        allow_opaque,
    )
}

#[napi]
pub fn office_placeholder_holds_prompt(
    screen: Utf16String,
    prompt: Utf16String,
    allow_opaque: bool,
) -> bool {
    decode(&screen, MAX_SCREEN_UNITS)
        .zip(decode(&prompt, MAX_PROMPT_UNITS))
        .is_some_and(|(screen, prompt)| {
            composer::placeholder_holds_prompt(&screen, &prompt, allow_opaque)
        })
}

#[napi]
pub fn office_prompt_still_in_composer(
    screen: Utf16String,
    prompt: Utf16String,
    glyph: Utf16String,
    allow_opaque: bool,
) -> Option<bool> {
    let prompt = decode(&prompt, MAX_PROMPT_UNITS);
    match read_evidence(&screen, prompt.as_deref(), &glyph, allow_opaque) {
        PromptEvidence::Present => Some(true),
        PromptEvidence::Empty => Some(false),
        PromptEvidence::Unverified => None,
    }
}

pub(super) fn read_evidence(
    screen: &[u16],
    prompt: Option<&str>,
    glyph: &[u16],
    allow_opaque: bool,
) -> PromptEvidence {
    let Some(screen) = decode(screen, MAX_SCREEN_UNITS) else {
        return PromptEvidence::Unverified;
    };
    let Ok(glyph) = String::from_utf16(glyph) else {
        return PromptEvidence::Unverified;
    };
    if let Some(prompt) = prompt {
        return composer::prompt_evidence(&screen, prompt, &glyph, allow_opaque);
    }
    if composer::body(&screen, &glyph).as_deref() == Some("") {
        PromptEvidence::Empty
    } else {
        PromptEvidence::Unverified
    }
}
