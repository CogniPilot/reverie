use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_environment::{
    EnvEntry, EnvironmentLaunchCheck, EnvironmentRemovals, EnvironmentRollback, SessionEnvironment,
};

#[napi(object)]
pub struct OfficeEnvEntry {
    pub key: Utf16String,
    pub value: Utf16String,
}

#[napi]
pub struct OfficeEnvironmentLaunchCheck(EnvironmentLaunchCheck);

#[napi]
pub struct OfficeEnvironmentRemovals(EnvironmentRemovals);

#[napi]
impl OfficeEnvironmentRemovals {
    #[napi(getter)]
    pub fn keys(&self) -> Option<Vec<Utf16String>> {
        wire_keys(self.0.keys())
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeSessionEnvironment(SessionEnvironment);

impl OfficeSessionEnvironment {
    pub(super) fn capture_rollback(&mut self) -> EnvironmentRollback {
        self.0.capture_rollback()
    }

    pub(super) fn restore_rollback(&mut self, snapshot: &EnvironmentRollback) -> bool {
        self.0.restore(snapshot)
    }

    pub(super) fn replace_account(&mut self, remove: Vec<Vec<u16>>, assign: Vec<OfficeEnvEntry>) {
        self.0.update(remove, Vec::new());
        self.select_account(assign);
    }

    pub(super) fn update_entries(&mut self, remove: Vec<Vec<u16>>, assign: Vec<OfficeEnvEntry>) {
        self.0.update(remove, entries(assign));
    }
}

#[napi]
impl OfficeSessionEnvironment {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn entries(&self) -> Option<Vec<OfficeEnvEntry>> {
        self.0.entries().map(wire_entries)
    }

    #[napi]
    pub fn get(&self, key: Utf16String) -> Option<Utf16String> {
        self.0.get(&key).map(wire_text)
    }

    #[napi]
    pub fn update(&mut self, remove: Vec<Utf16String>, assign: Vec<OfficeEnvEntry>) {
        self.update_entries(remove.into_iter().map(|key| key.to_vec()).collect(), assign);
    }

    #[napi]
    pub fn select_account(&mut self, assign: Vec<OfficeEnvEntry>) {
        self.0.select_account(entries(assign));
    }

    #[napi]
    pub fn persisted(&self, subscription: bool) -> Option<Vec<OfficeEnvEntry>> {
        let values = wire_entries(self.0.persisted(subscription));
        (!values.is_empty()).then_some(values)
    }

    #[napi]
    pub fn merge_launch(
        &mut self,
        assign: Vec<OfficeEnvEntry>,
        subscription: bool,
    ) -> Vec<Utf16String> {
        self.0
            .merge_launch(entries(assign), subscription)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    #[napi]
    pub fn capture_launch(&self, recipe: Utf16String) -> OfficeEnvironmentLaunchCheck {
        OfficeEnvironmentLaunchCheck(self.0.capture_launch(recipe.to_vec()))
    }

    #[napi]
    pub fn launch_current(
        &self,
        check: &OfficeEnvironmentLaunchCheck,
        recipe: Utf16String,
    ) -> bool {
        self.0.launch_current(&check.0, &recipe)
    }

    #[napi]
    pub fn pending_removals(&self) -> Option<Vec<Utf16String>> {
        wire_keys(self.0.removals())
    }

    #[napi]
    pub fn capture_removals(&self) -> OfficeEnvironmentRemovals {
        OfficeEnvironmentRemovals(self.0.capture_removals())
    }

    #[napi]
    pub fn acknowledge_removals(&mut self, sent: &OfficeEnvironmentRemovals) {
        self.0.acknowledge_removals(&sent.0);
    }
}

fn entries(values: Vec<OfficeEnvEntry>) -> Vec<EnvEntry> {
    values
        .into_iter()
        .map(|entry| (entry.key.to_vec(), entry.value.to_vec()))
        .collect()
}

fn wire_entries<'a>(entries: impl Iterator<Item = (&'a [u16], &'a [u16])>) -> Vec<OfficeEnvEntry> {
    entries
        .map(|(key, value)| OfficeEnvEntry {
            key: wire_text(key),
            value: wire_text(value),
        })
        .collect()
}

fn wire_keys<'a>(keys: impl Iterator<Item = &'a [u16]>) -> Option<Vec<Utf16String>> {
    let values: Vec<_> = keys.map(wire_text).collect();
    (!values.is_empty()).then_some(values)
}

fn wire_text(text: &[u16]) -> Utf16String {
    text.to_vec().into()
}
