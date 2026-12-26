use crate::node::{deadline::OfficePaneDeadline, terminal_composer::decode};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::{
    session_terminal::dialog::{DialogWake, PaneDialogWatch},
    terminal_composer::MAX_SCREEN_UNITS,
};
use tokio::sync::watch;

#[napi(object, object_from_js = false)]
pub struct OfficePaneDialogPoll {
    pub next: Option<OfficePaneDeadline>,
    pub capture: Option<u32>,
}

#[napi]
#[derive(Default)]
pub struct OfficePaneDialogWatch {
    dialog: PaneDialogWatch,
    scan_timer: Option<watch::Sender<()>>,
    input_timer: Option<watch::Sender<()>>,
}

#[napi]
impl OfficePaneDialogWatch {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn footer(&self) -> Option<Utf16String> {
        self.dialog.footer().map(|text| text.to_vec().into())
    }

    #[napi]
    pub fn schedule_scan(&mut self) -> Option<OfficePaneDeadline> {
        self.schedule(DialogWake::Scan)
    }

    #[napi]
    pub fn schedule_after_input(&mut self) -> Option<OfficePaneDeadline> {
        self.schedule(DialogWake::AfterInput)
    }

    #[napi]
    pub fn poll(&mut self, id: u32, working: bool) -> Option<OfficePaneDialogPoll> {
        let wake = self.dialog.take_timer(id)?;
        let next = match wake {
            DialogWake::Scan => {
                self.scan_timer = None;
                self.schedule_scan()
            }
            DialogWake::AfterInput => {
                self.input_timer = None;
                None
            }
        };
        let capture = if wake.should_read(working) {
            self.dialog.begin_capture()
        } else {
            None
        };
        Some(OfficePaneDialogPoll { next, capture })
    }

    #[napi]
    pub fn begin_capture(&mut self) -> Option<u32> {
        self.dialog.begin_capture()
    }

    #[napi]
    pub fn complete_capture(
        &mut self,
        id: u32,
        screen: Option<Utf16String>,
        working: bool,
    ) -> bool {
        let text = screen_text(screen.as_ref());
        self.dialog.complete_capture(id, text.as_deref(), working)
    }

    #[napi]
    pub fn note_working(&mut self) -> bool {
        self.dialog.note_working()
    }

    #[napi]
    pub fn discard_capture(&mut self) {
        self.dialog.discard_capture();
        self.input_timer = None;
    }

    #[napi]
    pub fn stop(&mut self) {
        self.dialog.stop();
        self.scan_timer = None;
        self.input_timer = None;
    }

    fn schedule(&mut self, wake: DialogWake) -> Option<OfficePaneDeadline> {
        let id = self.dialog.arm(wake)?;
        let (cancel, deadline) = OfficePaneDeadline::start(id, wake.delay_ms());
        match wake {
            DialogWake::Scan => self.scan_timer = Some(cancel),
            DialogWake::AfterInput => self.input_timer = Some(cancel),
        }
        Some(deadline)
    }
}

fn screen_text(screen: Option<&Utf16String>) -> Option<String> {
    screen.map(|text| decode(text, MAX_SCREEN_UNITS).unwrap_or_default())
}
