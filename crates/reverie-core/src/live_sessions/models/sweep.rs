//! A displaced model belongs to one registered session and owner. An old
//! endpoint response cannot mark the replacement or clear its newer notice.
use super::super::{Id, LiveSessions, SessionRegistration};
use super::{ModelUse, RunningModel, loaded_model};
use indexmap::IndexMap;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

pub(in crate::live_sessions) struct Displaced {
    registration: SessionRegistration,
    selection: ModelUse,
}

pub struct ModelSweep {
    clock: Weak<()>,
    endpoints: IndexMap<Id, Vec<Displaced>>,
}

impl ModelSweep {
    pub fn endpoints(&self) -> impl Iterator<Item = &[u16]> {
        self.endpoints.keys().map(Vec::as_slice)
    }
}

pub struct Displacement {
    pub session: Id,
    pub endpoint: Id,
    pub previous: Id,
    pub loaded: Id,
}

impl LiveSessions {
    pub fn begin_model_sweep(&mut self, selections: Vec<ModelUse>) -> ModelSweep {
        self.model_sweep = Arc::new(());
        let mut sweep = ModelSweep {
            clock: Arc::downgrade(&self.model_sweep),
            endpoints: IndexMap::new(),
        };
        let choices: IndexMap<_, _> = selections
            .into_iter()
            .map(|choice| (choice.session.clone(), choice))
            .collect();
        for (id, row) in &mut self.indices {
            if row.displacement.as_ref().is_some_and(|old| {
                !old.registration.current() || choices.get(id) != Some(&old.selection)
            }) {
                row.displacement = None;
            }
        }
        for (id, selection) in choices {
            if let Some(registration) = self.capture_registration(id)
                && self
                    .snapshot_id(&registration, selection.owner.as_deref())
                    .is_some()
            {
                sweep
                    .endpoints
                    .entry(selection.endpoint.clone())
                    .or_default()
                    .push(Displaced {
                        registration,
                        selection,
                    });
            }
        }
        sweep
    }

    pub fn finish_model_sweep(
        &mut self,
        sweep: ModelSweep,
        readings: HashMap<Id, Vec<RunningModel>>,
        selections: &[ModelUse],
    ) -> Vec<Displacement> {
        if !sweep.clock.ptr_eq(&Arc::downgrade(&self.model_sweep)) {
            return Vec::new();
        }
        let current: HashMap<_, _> = selections.iter().map(|row| (&row.session, row)).collect();
        let mut notices = Vec::new();
        for (endpoint, group) in sweep.endpoints {
            let Some(running) = readings.get(&endpoint) else {
                continue;
            };
            let Some(loaded) = loaded_model(running) else {
                continue;
            };
            let unchanged = group
                .into_iter()
                .filter(|row| current.get(&row.selection.session).copied() == Some(&row.selection));
            notices.extend(unchanged.filter_map(|row| self.observe_model(row, loaded, running)));
        }
        notices
    }

    fn observe_model(
        &mut self,
        candidate: Displaced,
        loaded: &[u16],
        running: &[RunningModel],
    ) -> Option<Displacement> {
        let choice = &candidate.selection;
        let id = self.snapshot_id(&candidate.registration, choice.owner.as_deref())?;
        if self.cleanup_pending(id) {
            return None;
        }
        let row = self.indices.get_mut(id)?;
        if running.iter().any(|model| model.model == choice.model) {
            row.displacement = None;
            return None;
        }
        if row.displacement.is_some() {
            return None;
        }
        let notice = Displacement {
            session: choice.session.clone(),
            endpoint: choice.endpoint.clone(),
            previous: choice.model.clone(),
            loaded: loaded.to_vec(),
        };
        row.displacement = Some(candidate);
        Some(notice)
    }
}
