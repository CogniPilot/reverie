//! Node representation of application-owned runtime model evidence.
use super::OfficeSessionRuntime;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::runtime::DisplayConfigRead;

#[napi]
pub struct OfficeDisplayConfigRead(DisplayConfigRead);

#[napi(object, object_from_js = false)]
pub struct OfficeDisplayModel {
    pub model: String,
    pub source: String,
}

#[napi]
impl OfficeSessionRuntime {
    #[napi]
    pub fn note_model_report(&mut self, source: String, report: Utf16String) -> bool {
        self.owner.note_model_report(&source, &report)
    }

    #[napi]
    pub fn display_model(
        &self,
        custom: Option<String>,
        launch: Option<String>,
    ) -> Option<OfficeDisplayModel> {
        self.owner
            .display_model(custom.as_deref(), launch.as_deref())
            .map(|value| OfficeDisplayModel {
                model: value.model,
                source: value.source.code().into(),
            })
    }

    #[napi]
    pub fn begin_display_config(&mut self) -> OfficeDisplayConfigRead {
        OfficeDisplayConfigRead(self.owner.begin_display_config())
    }

    #[napi]
    pub fn observe_display_config(
        &mut self,
        read: &OfficeDisplayConfigRead,
        model: Option<String>,
    ) -> bool {
        self.owner.observe_display_config(&read.0, model)
    }

    #[napi]
    pub fn cancel_display_config(&mut self) {
        self.owner.cancel_display_config();
    }
}
