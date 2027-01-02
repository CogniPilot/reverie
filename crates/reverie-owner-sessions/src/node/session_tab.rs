//! Node transport for the native live tab settings.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::creation::TabCreation;
use reverie_core::{
    session_auto_name::{SubmittedPromptTracker, derive},
    session_tab::SessionTab,
};
use std::{cell::RefCell, rc::Rc};

#[napi]
pub struct OfficeSessionTab(Rc<RefCell<SessionTab>>);

impl OfficeSessionTab {
    pub(super) fn from_shared(tab: Rc<RefCell<SessionTab>>) -> Self {
        Self(tab)
    }
    pub(super) fn shared(&self) -> Rc<RefCell<SessionTab>> {
        Rc::clone(&self.0)
    }
}

#[napi]
pub fn office_derive_session_title(prompt: Utf16String) -> Option<Utf16String> {
    derive(&prompt).map(Into::into)
}

#[napi]
#[derive(Default)]
pub struct OfficeSubmittedPromptTracker(SubmittedPromptTracker);

#[napi]
impl OfficeSubmittedPromptTracker {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn feed(&mut self, input: Utf16String) -> Vec<Utf16String> {
        self.0.feed(&input).into_iter().map(Into::into).collect()
    }
}

#[napi]
impl OfficeSessionTab {
    #[napi(constructor)]
    pub fn new(name: Utf16String, source: Option<String>) -> Self {
        Self::from_shared(
            TabCreation {
                name: name.to_vec(),
                source,
            }
            .create(),
        )
    }

    #[napi(getter)]
    pub fn name(&self) -> Utf16String {
        self.0.borrow().name().to_vec().into()
    }

    #[napi(getter)]
    pub fn name_source(&self) -> String {
        self.0.borrow().name_source().into()
    }

    #[napi]
    pub fn rename(&mut self, name: Utf16String) {
        self.0.borrow_mut().rename(name.to_vec());
    }

    #[napi]
    pub fn rename_if_changed(&mut self, name: Utf16String) -> bool {
        self.0.borrow_mut().rename_if_changed(name.to_vec())
    }

    #[napi]
    pub fn auto_name_title(&mut self, title: Utf16String, max_units: u32) -> bool {
        self.0
            .borrow_mut()
            .auto_name_title(&title, max_units as usize)
    }

    #[napi(getter)]
    pub fn color(&self) -> String {
        self.0.borrow().color().into()
    }

    #[napi]
    pub fn set_color(&mut self, color: String) -> bool {
        self.0.borrow_mut().set_color(&color)
    }

    #[napi(getter)]
    pub fn pinned_at(&self) -> Option<f64> {
        self.0.borrow().pinned_at()
    }

    #[napi]
    pub fn set_pin(&mut self, pinned: bool, at: f64) {
        self.0.borrow_mut().set_pin(pinned, at);
    }

    #[napi(getter)]
    pub fn image_watcher(&self) -> bool {
        self.0.borrow().image_watcher()
    }

    #[napi(setter)]
    pub fn set_image_watcher(&mut self, enabled: bool) {
        self.0.borrow_mut().set_image_watcher(enabled);
    }

    #[napi(getter)]
    pub fn flicker_filter(&self) -> bool {
        self.0.borrow().flicker_filter()
    }

    #[napi(setter)]
    pub fn set_flicker_filter(&mut self, enabled: bool) {
        self.0.borrow_mut().set_flicker_filter(enabled);
    }
}
