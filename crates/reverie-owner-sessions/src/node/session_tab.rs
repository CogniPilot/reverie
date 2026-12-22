//! Node transport for the native live tab settings.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_tab::{SessionTab, generated_name};

#[napi]
pub struct OfficeSessionTab(SessionTab);

#[napi]
pub fn office_generated_session_name(name: Utf16String) -> bool {
    generated_name(&name)
}

#[napi]
impl OfficeSessionTab {
    #[napi(constructor)]
    pub fn new(name: Utf16String, source: Option<String>) -> Self {
        Self(SessionTab::new(name.to_vec(), source))
    }

    #[napi(getter)]
    pub fn name(&self) -> Utf16String {
        self.0.name().to_vec().into()
    }

    #[napi(getter)]
    pub fn name_source(&self) -> String {
        self.0.name_source().into()
    }

    #[napi]
    pub fn rename(&mut self, name: Utf16String) {
        self.0.rename(name.to_vec());
    }

    #[napi]
    pub fn auto_name(&mut self, name: Utf16String) -> bool {
        self.0.auto_name(&name)
    }

    #[napi(getter)]
    pub fn color(&self) -> String {
        self.0.color().into()
    }

    #[napi]
    pub fn set_color(&mut self, color: String) {
        self.0.set_color(&color);
    }

    #[napi(getter)]
    pub fn pinned_at(&self) -> Option<f64> {
        self.0.pinned_at()
    }

    #[napi]
    pub fn set_pin(&mut self, pinned: bool, at: f64) {
        self.0.set_pin(pinned, at);
    }

    #[napi(getter)]
    pub fn image_watcher(&self) -> bool {
        self.0.image_watcher()
    }

    #[napi(setter)]
    pub fn set_image_watcher(&mut self, enabled: bool) {
        self.0.set_image_watcher(enabled);
    }

    #[napi(getter)]
    pub fn flicker_filter(&self) -> bool {
        self.0.flicker_filter()
    }

    #[napi(setter)]
    pub fn set_flicker_filter(&mut self, enabled: bool) {
        self.0.set_flicker_filter(enabled);
    }
}
