use super::{OfficeMuxWrite, OfficeSessionTerminal};
use crate::node::terminal_composer::decode;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_terminal::{CapacityComposerWrite, ComposerHold};
use reverie_core::terminal_composer::MAX_SCREEN_UNITS;

#[napi]
pub struct OfficeComposerHold(ComposerHold);

#[napi]
pub struct OfficeCapacityComposerWrite(CapacityComposerWrite);

#[napi]
impl OfficeSessionTerminal {
    #[napi(getter)]
    pub fn composer_held_by_move(&self) -> bool {
        self.terminal.composer_held_by_move()
    }

    #[napi(getter)]
    pub fn composer_held_for_recovery(&self) -> bool {
        self.terminal.composer_held_for_recovery()
    }

    #[napi]
    pub fn hold_composer_for_move(&mut self) -> OfficeComposerHold {
        OfficeComposerHold(self.terminal.hold_composer_for_move())
    }

    #[napi]
    pub fn hold_composer_for_recovery(&mut self) -> Option<OfficeComposerHold> {
        self.terminal
            .hold_composer_for_recovery()
            .map(OfficeComposerHold)
    }

    #[napi]
    pub fn release_composer_hold(&mut self, hold: &OfficeComposerHold) -> bool {
        self.terminal.release_composer_hold(&hold.0)
    }

    #[napi]
    pub fn composer_wake_blocked(
        &self,
        working: bool,
        worker_pane_ended: bool,
        original: Option<&OfficeMuxWrite>,
        enter: Option<&OfficeMuxWrite>,
    ) -> bool {
        self.terminal.composer_wake_blocked(
            original.map(|write| &write.0),
            enter.map(|write| &write.0),
            working,
            worker_pane_ended,
        )
    }

    #[napi(getter)]
    pub fn capacity_composer_held(&self) -> bool {
        self.terminal.capacity_composer_held()
    }

    #[napi(getter)]
    pub fn capacity_composer_needs_screen(&self) -> bool {
        self.terminal.capacity_composer_needs_screen()
    }

    #[napi]
    pub fn begin_capacity_composer_write(&mut self) -> Option<OfficeCapacityComposerWrite> {
        self.terminal
            .begin_capacity_composer_write()
            .map(OfficeCapacityComposerWrite)
    }

    #[napi]
    pub fn finish_capacity_composer_write(
        &mut self,
        write: &OfficeCapacityComposerWrite,
        sent: bool,
        typed_unsent: bool,
    ) {
        self.terminal
            .finish_capacity_composer_write(&write.0, sent, typed_unsent);
    }

    #[napi]
    pub fn reconcile_capacity_composer(
        &mut self,
        glyph: Utf16String,
        screen: Option<Utf16String>,
    ) -> bool {
        let glyph = String::from_utf16(&glyph).unwrap_or_default();
        let screen = screen.and_then(|screen| decode(&screen, MAX_SCREEN_UNITS));
        self.terminal
            .reconcile_capacity_composer(screen.as_deref(), &glyph)
    }

    #[napi]
    pub fn record_person_input(&mut self, monotonic: f64) {
        self.terminal.record_person_input(monotonic);
    }

    #[napi]
    pub fn person_typed_within(&self, monotonic: f64, limit_ms: f64) -> bool {
        self.terminal.person_typed_within(monotonic, limit_ms)
    }
}
