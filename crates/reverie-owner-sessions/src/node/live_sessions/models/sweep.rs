//! Capture native registrations before the console performs endpoint I/O.
use super::{OfficeLiveSessions, OfficeModelUse, OfficeRunningModel, observations};
use napi::bindgen_prelude::{ClassInstance, Utf16String};
use napi_derive::napi;
use reverie_core::live_sessions::models::{ModelSweep, ModelUse};

#[napi]
pub struct OfficeModelSweep(Option<ModelSweep>);

#[napi(object, object_to_js = false)]
pub struct OfficeModelReading {
    pub endpoint_id: Utf16String,
    pub running: Vec<OfficeRunningModel>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeModelDisplacement {
    pub session_id: Utf16String,
    pub endpoint_id: Utf16String,
    pub previous_model: Utf16String,
    pub currently_loaded_model: Utf16String,
}

#[napi]
impl OfficeModelSweep {
    #[napi(getter)]
    pub fn endpoints(&self) -> Vec<Utf16String> {
        self.0
            .iter()
            .flat_map(ModelSweep::endpoints)
            .map(|id| id.to_vec().into())
            .collect()
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn begin_model_sweep(&mut self, rows: Vec<OfficeModelUse>) -> OfficeModelSweep {
        let choices = rows.into_iter().map(ModelUse::from).collect();
        OfficeModelSweep(Some(self.0.begin_model_sweep(choices)))
    }

    #[napi]
    pub fn finish_model_sweep(
        &mut self,
        mut sweep: ClassInstance<'_, OfficeModelSweep>,
        readings: Vec<OfficeModelReading>,
        current: Vec<OfficeModelUse>,
    ) -> Vec<OfficeModelDisplacement> {
        let Some(sweep) = sweep.0.take() else {
            return Vec::new();
        };
        let readings = readings
            .into_iter()
            .map(|row| (row.endpoint_id.to_vec(), observations(row.running)))
            .collect();
        let current: Vec<_> = current.into_iter().map(ModelUse::from).collect();
        self.0
            .finish_model_sweep(sweep, readings, &current)
            .into_iter()
            .map(|notice| OfficeModelDisplacement {
                session_id: notice.session.into(),
                endpoint_id: notice.endpoint.into(),
                previous_model: notice.previous.into(),
                currently_loaded_model: notice.loaded.into(),
            })
            .collect()
    }
}
