use super::OfficeSessionTerminal;
use crate::node::{deadline::OfficePaneDeadline, terminal_composer::decode};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::{
    chat_message::trim,
    session_terminal::office_text::{OfficeComposerRefusal, SweepTicket},
    terminal_composer::{MAX_PROMPT_UNITS, MAX_SCREEN_UNITS},
};

#[napi(object, object_from_js = false)]
pub struct OfficeSweepVisit {
    pub candidate: Option<Utf16String>,
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn office_composer_wake_refusal(
        &mut self,
        glyph: Utf16String,
        require_empty: bool,
        now: f64,
        screen: Option<Utf16String>,
    ) -> Option<&'static str> {
        let glyph = String::from_utf16(&glyph).unwrap_or_default();
        let screen = screen.and_then(|screen| decode(&screen, MAX_SCREEN_UNITS));
        self.terminal
            .office_composer_wake_refusal(screen.as_deref(), &glyph, require_empty, now as u64)
            .map(|refusal| match refusal {
                OfficeComposerRefusal::Busy => "busy",
                OfficeComposerRefusal::ComposerText => "composer_text",
            })
    }

    #[napi(getter)]
    pub fn office_composer_resubmit_blocked(&self) -> bool {
        self.terminal.office_composer_resubmit_blocked()
    }

    #[napi]
    pub fn office_composer_stranded_target(
        &self,
        text: Utf16String,
        screen: Utf16String,
        glyph: Utf16String,
    ) -> Option<String> {
        if trim(&text).is_empty() {
            return None;
        }
        let glyph = String::from_utf16(&glyph).ok()?;
        let screen = decode(&screen, MAX_SCREEN_UNITS)?;
        let preferred = decode(&text, MAX_PROMPT_UNITS);
        self.terminal
            .office_composer_stranded_target(preferred.as_deref(), &screen, &glyph)
    }

    #[napi]
    pub fn office_composer_count(&mut self, now: f64) -> u32 {
        self.terminal.office_composer_count(now as u64) as u32
    }

    #[napi]
    pub fn note_office_composer_text(
        &mut self,
        text: Utf16String,
        seen: bool,
        now: f64,
    ) -> Option<OfficePaneDeadline> {
        let ticket = self
            .terminal
            .note_office_composer_text(&text, seen, now as u64)?;
        Some(self.start_office_sweep_timer(ticket))
    }

    #[napi]
    pub fn note_office_composer_outcome(
        &mut self,
        text: Utf16String,
        submitted: bool,
        now: f64,
    ) -> Option<OfficePaneDeadline> {
        if submitted {
            self.office_sweep_timer = None;
        }
        let ticket = self
            .terminal
            .note_office_composer_outcome(&text, submitted, now as u64)?;
        Some(self.start_office_sweep_timer(ticket))
    }

    #[napi]
    pub fn begin_office_composer_sweep(&mut self, id: u32, now: f64) -> Option<OfficeSweepVisit> {
        let visit = self.terminal.begin_office_composer_sweep(id, now as u64)?;
        self.office_sweep_timer = None;
        Some(OfficeSweepVisit {
            candidate: visit.candidate.map(Into::into),
        })
    }

    #[napi]
    pub fn finish_office_composer_sweep(
        &mut self,
        id: u32,
        attempted: bool,
        now: f64,
    ) -> Option<OfficePaneDeadline> {
        let ticket = self
            .terminal
            .finish_office_composer_sweep(id, attempted, now as u64)?;
        Some(self.start_office_sweep_timer(ticket))
    }

    #[napi]
    pub fn cancel_office_composer_sweep(&mut self) {
        self.terminal.cancel_office_composer_sweep();
        self.office_sweep_timer = None;
    }
}

impl OfficeSessionTerminal {
    fn start_office_sweep_timer(&mut self, ticket: SweepTicket) -> OfficePaneDeadline {
        let (cancel, deadline) = OfficePaneDeadline::start(ticket.id, ticket.delay_ms);
        self.office_sweep_timer = Some(cancel);
        deadline
    }
}
