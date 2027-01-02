use crate::node::deadline::OfficePaneDeadline;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::dialog_watch::DialogWatch;

#[napi(object, object_from_js = false)]
pub struct OfficePaneDialogPoll {
    pub next: Option<OfficePaneDeadline>,
    pub capture: Option<u32>,
}

#[napi]
#[derive(Default)]
pub struct OfficePaneDialogWatch {
    dialog: DialogWatch,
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
        self.dialog
            .schedule_scan()
            .map(OfficePaneDeadline::from_observation)
    }

    #[napi]
    pub fn schedule_after_input(&mut self) -> Option<OfficePaneDeadline> {
        self.dialog
            .schedule_after_input()
            .map(OfficePaneDeadline::from_observation)
    }

    #[napi]
    pub fn poll(&mut self, id: u32, working: bool) -> Option<OfficePaneDialogPoll> {
        self.dialog
            .poll(id, working)
            .map(|poll| OfficePaneDialogPoll {
                next: poll.next.map(OfficePaneDeadline::from_observation),
                capture: poll.capture,
            })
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
        self.dialog
            .complete_capture(id, screen.as_ref().map(|units| &units[..]), working)
    }

    #[napi]
    pub fn note_working(&mut self) -> bool {
        self.dialog.note_working()
    }

    #[napi]
    pub fn discard_capture(&mut self) {
        self.dialog.discard_capture();
    }

    #[napi]
    pub fn stop(&mut self) {
        self.dialog.stop();
    }
}
