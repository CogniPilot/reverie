//! Paired Office transport for composer delivery decisions.
pub mod submit;

use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::terminal_composer::delivery::{
    KEY_SETTLE_MS, OPEN_CODE_PASTE_FLOOR_MS, OpenCodeShellGuard, PasteSettle, ShellStep,
    guard_open_code_text, open_code_shell_footer, settle_budget_ms,
};
use std::time::Duration;

#[napi(object)]
pub struct OfficePasteDelay {
    pub delay_ms: u32,
    pub read_pane: bool,
}

#[napi]
pub struct OfficePasteSettle(PasteSettle);

#[napi]
impl OfficePasteSettle {
    #[napi(constructor)]
    pub fn new(units: u32, floor_ms: Option<u32>) -> Self {
        Self(PasteSettle::new(units, floor_ms.unwrap_or(KEY_SETTLE_MS)))
    }

    #[napi]
    pub fn advance(&mut self, screen: Option<Utf16String>) -> Option<OfficePasteDelay> {
        let step = self.0.advance(screen.map(|frame| frame.to_vec()))?;
        Some(OfficePasteDelay {
            delay_ms: step.delay_ms,
            read_pane: step.read_pane,
        })
    }

    #[napi(getter)]
    pub fn waited_ms(&self) -> u32 {
        self.0.waited_ms()
    }
}

#[napi]
pub fn office_paste_settle_budget(units: u32, floor_ms: Option<u32>) -> u32 {
    settle_budget_ms(units, floor_ms.unwrap_or(KEY_SETTLE_MS))
}

#[napi]
pub fn office_open_code_paste_floor() -> u32 {
    OPEN_CODE_PASTE_FLOOR_MS
}

#[napi]
pub async fn office_terminal_delivery_sleep(delay_ms: u32) {
    tokio::time::sleep(Duration::from_millis(u64::from(delay_ms))).await;
}

#[napi]
pub fn office_guard_open_code_text(text: Utf16String, keep_leading: bool) -> Utf16String {
    guard_open_code_text(&text, keep_leading).into()
}

#[napi]
pub fn office_open_code_shell_footer(screen: Option<Utf16String>) -> bool {
    screen.is_some_and(|screen| open_code_shell_footer(&String::from_utf16_lossy(&screen)))
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeShellAction {
    ReadAgain,
    Escape,
    Ready,
    Blocked,
}

#[napi(object)]
pub struct OfficeShellDecision {
    pub action: OfficeShellAction,
    pub delay_ms: u32,
}

#[napi]
pub struct OfficeOpenCodeShellGuard(OpenCodeShellGuard);

#[napi]
impl OfficeOpenCodeShellGuard {
    #[napi(constructor)]
    pub fn new(text: Utf16String, person: bool) -> Self {
        Self(OpenCodeShellGuard::for_delivery(&text, person))
    }

    #[napi(getter)]
    pub fn needs_footer(&self) -> bool {
        self.0.needs_footer()
    }

    #[napi]
    pub fn observe(&mut self, screen: Option<Utf16String>) -> OfficeShellDecision {
        let step = self.0.observe(office_open_code_shell_footer(screen));
        let action = match step {
            ShellStep::ReadAgain => OfficeShellAction::ReadAgain,
            ShellStep::Escape => OfficeShellAction::Escape,
            ShellStep::Ready => OfficeShellAction::Ready,
            ShellStep::Blocked => OfficeShellAction::Blocked,
        };
        OfficeShellDecision {
            action,
            delay_ms: step.delay_ms(),
        }
    }
}
