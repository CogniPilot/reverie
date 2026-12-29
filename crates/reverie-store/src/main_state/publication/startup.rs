//! Select the main state, bind the exact bytes used for fallback and build
//! the saved registry before handing the console its public fields.
#[cfg(test)]
mod tests;
mod watchers;

use super::{DecodeFailure, MainStatePublication, ObservedRevision, decode};
use crate::{
    error::{Result, StoreError, StoreFault, need},
    main_state::{
        ApplicationFields, SessionFragments, tab_layout::state::Layouts, usage::UsageHistory, wire,
    },
};
use reverie_contracts::{
    js_json::{Object, Value},
    provider_launch::STATE_KEY,
};
use std::sync::Arc;

pub(in crate::main_state) enum InitialFile {
    Missing,
    Present(Arc<[u8]>),
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateOrigin {
    New,
    Main,
    Backup,
    HeldBackup,
    Held,
}

pub struct MainStateImport {
    pub sessions: SessionFragments,
    pub layouts: Layouts,
    pub usage: UsageHistory,
    pub metadata: ApplicationFields,
    pub history: Option<String>,
    pub origin: StateOrigin,
}

pub(in crate::main_state) struct StateStartup {
    state: MainStateImport,
    revision: ObservedRevision,
}

impl MainStatePublication {
    /// Install the records together with the revision that produced them.
    /// A later read cannot upgrade a failed observation to an empty file.
    pub(in crate::main_state) fn initialize(
        &mut self,
        startup: StateStartup,
    ) -> Result<MainStateImport> {
        need(
            matches!(self.revision, ObservedRevision::Unobserved),
            StoreFault::Changed,
        )?;
        self.revision = startup.revision;
        self.import_denials(&startup.state);
        Ok(startup.state)
    }

    pub(super) fn import_denials(&mut self, state: &MainStateImport) {
        self.loaded_launches.clear();
        let fallback = matches!(state.origin, StateOrigin::Backup | StateOrigin::HeldBackup);
        let imported = self
            .denials
            .observe_saved(state.history.as_deref(), fallback);
        if matches!(state.origin, StateOrigin::Held | StateOrigin::HeldBackup) {
            self.denials.hold();
        }
        if state.origin == StateOrigin::Main && self.denials.observed() {
            self.loaded_launches
                .extend(imported.into_iter().map(|(id, _)| id));
        }
    }
}

impl StateStartup {
    /// A valid primary never opens the backup.
    pub(in crate::main_state) fn read(
        defaults: &str,
        main: InitialFile,
        backup: impl FnOnce() -> InitialFile,
    ) -> Result<Self> {
        let initial = object(defaults)?;
        let revision = match main {
            InitialFile::Present(bytes) => match decode(&bytes) {
                Ok(document) => {
                    if let Ok(state) = assemble(&initial, document, StateOrigin::Main) {
                        return Ok(Self {
                            state,
                            revision: ObservedRevision::Present(bytes),
                        });
                    }
                    ObservedRevision::Unavailable
                }
                Err(DecodeFailure::Malformed) => ObservedRevision::Present(bytes),
                Err(DecodeFailure::Unsupported) => ObservedRevision::Unavailable,
            },
            InitialFile::Missing => ObservedRevision::Missing,
            InitialFile::Unavailable => ObservedRevision::Unavailable,
        };
        Self::fallback(&initial, revision, backup())
    }

    fn fallback(initial: &Object, revision: ObservedRevision, backup: InitialFile) -> Result<Self> {
        if matches!(revision, ObservedRevision::Missing) && matches!(backup, InitialFile::Missing) {
            return Ok(Self {
                state: assemble(initial, Object::default(), StateOrigin::New)?,
                revision: ObservedRevision::Missing,
            });
        }
        if let InitialFile::Present(bytes) = backup {
            let (revision, origin) = recovery(revision, bytes.clone());
            if let Ok(state) = restore(initial, &bytes, origin, None) {
                return Ok(Self { state, revision });
            }
        }
        Ok(Self {
            state: assemble(initial, Object::default(), StateOrigin::Held)?,
            revision: ObservedRevision::Unavailable,
        })
    }
}

fn recovery(revision: ObservedRevision, backup: Arc<[u8]>) -> (ObservedRevision, StateOrigin) {
    let main = match revision {
        ObservedRevision::Present(bytes) => Some(bytes),
        ObservedRevision::Missing => None,
        _ => return (ObservedRevision::Unavailable, StateOrigin::HeldBackup),
    };
    (
        ObservedRevision::Recovered { main, backup },
        StateOrigin::Backup,
    )
}

impl MainStateImport {
    /// A reset replaces the records without changing the writer's disk observation.
    pub fn fresh(defaults: &str) -> Result<Self> {
        assemble(&object(defaults)?, Object::default(), StateOrigin::New)
    }

    /// Explicit restoration keeps current watch and delivery evidence. It does
    /// not replace the running writer's original disk revision.
    pub(super) fn from_backup(
        defaults: &str,
        backup: &[u8],
        retained: &ApplicationFields,
    ) -> Result<Self> {
        restore(
            &object(defaults)?,
            backup,
            StateOrigin::Backup,
            Some(retained.watcher_records()),
        )
    }
}

fn invalid() -> StoreError {
    StoreError::Refused(StoreFault::Changed)
}

fn object(wire: &str) -> Result<Object> {
    decode(wire.as_bytes()).map_err(|_| invalid())
}

fn restore(
    initial: &Object,
    bytes: &[u8],
    origin: StateOrigin,
    retained: Option<Object>,
) -> Result<MainStateImport> {
    let mut document = decode(bytes).map_err(|_| invalid())?;
    watchers::fence(&mut document, retained)?;
    assemble(initial, document, origin)
}

fn take_table(document: &mut Object, key: &str) -> Result<Option<Object>> {
    match document.remove_named(key) {
        Some(Value::Object(rows)) => Ok(Some(rows)),
        None | Some(Value::Null) => Ok(None),
        _ => Err(invalid()),
    }
}

fn complete_settings(saved: &mut Object, initial: &Object) -> Result<()> {
    let mut config = take_table(saved, "config")?.unwrap_or_default();
    if let Some(Value::Object(defaults)) = initial.get("config") {
        for (key, value) in defaults.entries() {
            if config.get_units(key).is_none() {
                config.insert(key.clone(), value.clone());
            }
        }
    }
    saved.set("config", Value::Object(config));
    Ok(())
}

fn assemble(initial: &Object, mut saved: Object, origin: StateOrigin) -> Result<MainStateImport> {
    let mut sessions = SessionFragments::default();
    for (id, row) in take_table(&mut saved, "sessions")?
        .unwrap_or_default()
        .into_entries()
    {
        sessions.set(id, wire(&row)).map_err(|_| invalid())?;
    }
    let history = saved.remove_named(STATE_KEY).as_ref().map(wire);
    // Keep the old object-spread semantics for legacy task tables without
    // copying ordinary object rows.
    if !matches!(saved.get("tasks"), None | Some(Value::Object(_))) {
        saved.set("tasks", Value::Object(Object::spread(saved.get("tasks"))));
    }
    complete_settings(&mut saved, initial)?;
    let mut metadata = initial.clone();
    metadata.remove_named("sessions");
    for (key, value) in saved.into_entries() {
        metadata.insert(key, value);
    }
    let global = metadata
        .remove_named("globalStats")
        .filter(|value| !matches!(value, Value::Null))
        .or_else(|| initial.get("globalStats").cloned())
        .unwrap_or(Value::Null);
    let history_stats = metadata
        .remove_named("tokenStats")
        .filter(|value| !matches!(value, Value::Null));
    Ok(MainStateImport {
        sessions,
        layouts: Layouts::from_values(
            metadata.remove_named("sessionOrder"),
            metadata.remove_named("tabLayouts"),
        ),
        usage: UsageHistory::from_values(global, history_stats),
        metadata: ApplicationFields::from_import(metadata),
        history,
        origin,
    })
}
