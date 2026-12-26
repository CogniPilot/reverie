//! Native custody of the model evidence for a live session header.
use super::OfficeSessionRuntime;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_terminal::runtime::RuntimeGeneration;
use reverie_pane_activity::display_model::{
    DisplayModel, ModelEvidence, ModelSource, resolve_display_model, sanitize_model_name,
};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct ModelObservations {
    reported: Option<DisplayModel>,
    config: Option<String>,
    pending: Option<Arc<()>>,
}

#[napi]
pub struct OfficeDisplayConfigRead {
    generation: RuntimeGeneration,
    request: Arc<()>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeDisplayModel {
    pub model: String,
    pub source: String,
}

#[napi]
impl OfficeSessionRuntime {
    #[napi]
    pub fn note_model_report(&mut self, source: String, report: Utf16String) -> bool {
        let Some(source) = ModelSource::from_report_code(&source) else {
            return false;
        };
        let Some(model) = sanitize_model_name(&String::from_utf16_lossy(&report)) else {
            return false;
        };
        let reported = DisplayModel { model, source };
        if self.display.reported.as_ref() == Some(&reported) {
            return false;
        }
        self.display.reported = Some(reported);
        true
    }

    #[napi]
    pub fn display_model(
        &self,
        custom: Option<String>,
        launch: Option<String>,
    ) -> Option<OfficeDisplayModel> {
        resolve_display_model(&ModelEvidence {
            custom_model_id: custom.as_deref(),
            reported: self.display.reported.as_ref(),
            config_model: self.display.config.as_deref(),
            launch_model: launch.as_deref(),
        })
        .map(|value| OfficeDisplayModel {
            model: value.model,
            source: value.source.code().into(),
        })
    }

    #[napi]
    pub fn begin_display_config(&mut self) -> OfficeDisplayConfigRead {
        let request = Arc::new(());
        self.display.pending = Some(Arc::clone(&request));
        OfficeDisplayConfigRead {
            generation: self.runtime.borrow().generation(),
            request,
        }
    }

    #[napi]
    pub fn observe_display_config(
        &mut self,
        read: &OfficeDisplayConfigRead,
        model: Option<String>,
    ) -> bool {
        let current = self
            .display
            .pending
            .as_ref()
            .is_some_and(|request| Arc::ptr_eq(request, &read.request))
            && self.runtime.borrow().generation_current(&read.generation);
        if !current {
            return false;
        }
        self.cancel_display_config();
        let model = model.filter(|value| !value.is_empty());
        if self.display.config == model {
            return false;
        }
        self.display.config = model;
        true
    }

    #[napi]
    pub fn cancel_display_config(&mut self) {
        self.display.pending = None;
    }
}
