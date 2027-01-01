//! Only the original display read can publish evidence into a runtime header.
use super::RuntimeOwner;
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

pub struct DisplayConfigRead {
    generation: RuntimeGeneration,
    request: Arc<()>,
}

impl RuntimeOwner {
    pub fn note_model_report(&mut self, source: &str, report: &[u16]) -> bool {
        let Some(source) = ModelSource::from_report_code(source) else {
            return false;
        };
        let Some(model) = sanitize_model_name(&String::from_utf16_lossy(report)) else {
            return false;
        };
        let reported = DisplayModel { model, source };
        if self.display.reported.as_ref() == Some(&reported) {
            return false;
        }
        self.display.reported = Some(reported);
        true
    }

    pub fn display_model(
        &self,
        custom: Option<&str>,
        launch: Option<&str>,
    ) -> Option<DisplayModel> {
        resolve_display_model(&ModelEvidence {
            custom_model_id: custom,
            reported: self.display.reported.as_ref(),
            config_model: self.display.config.as_deref(),
            launch_model: launch,
        })
    }

    pub fn begin_display_config(&mut self) -> DisplayConfigRead {
        let request = Arc::new(());
        self.display.pending = Some(Arc::clone(&request));
        DisplayConfigRead {
            generation: self.runtime.borrow().generation(),
            request,
        }
    }

    pub fn observe_display_config(
        &mut self,
        read: &DisplayConfigRead,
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

    pub fn cancel_display_config(&mut self) {
        self.display.pending = None;
    }
}
