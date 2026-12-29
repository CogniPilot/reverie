//! The application can edit configuration and scheduler rows. Other imported
//! fields, including retired task data, can only travel through unchanged.
use super::wire;
use indexmap::IndexMap;
use reverie_contracts::js_json::{self, Object, Value};
use std::sync::{Arc, OnceLock};

#[cfg(test)]
mod tests;

type Key = Vec<u16>;

#[derive(Clone, Copy)]
pub enum ApplicationKey {
    Config,
    Jobs,
    Runs,
}

impl ApplicationKey {
    const ALL: [Self; 3] = [Self::Config, Self::Jobs, Self::Runs];

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.as_str() == key)
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Jobs => "cronJobs",
            Self::Runs => "cronJobRuns",
        }
    }

    fn name(self) -> Key {
        self.as_str().encode_utf16().collect()
    }
}

struct Entry {
    data: Value,
    encoded: OnceLock<String>,
}

impl Clone for Entry {
    fn clone(&self) -> Self {
        // The copy is about to change. Keep only the original's encoded cache.
        Self::new(self.data.clone())
    }
}

impl Entry {
    fn new(data: Value) -> Self {
        Self {
            data,
            encoded: OnceLock::new(),
        }
    }

    fn json(&self) -> &str {
        self.encoded.get_or_init(|| wire(&self.data))
    }
}

/// An absent table also has an identity. Reset, restore and byte-identical
/// replacement must all invalidate previously selected edits.
#[derive(Default)]
pub struct ApplicationFields {
    fields: IndexMap<Key, Arc<Entry>>,
    revisions: [Arc<()>; ApplicationKey::ALL.len()],
    origin: Arc<()>,
}

pub struct FieldEdit {
    key: ApplicationKey,
    row: Option<Key>,
    expected: Arc<()>,
}

impl ApplicationFields {
    pub(super) fn from_import(data: Object) -> Self {
        Self {
            fields: data
                .into_entries()
                .into_iter()
                .map(|(key, value)| (key, Arc::new(Entry::new(value))))
                .collect(),
            ..Self::default()
        }
    }

    pub(super) fn fragments(&self) -> IndexMap<Key, &str> {
        self.fields
            .iter()
            .map(|(key, entry)| (key.clone(), entry.json()))
            .collect()
    }

    pub fn json(&self) -> String {
        let mut output = String::from("{");
        super::records::write_fields(&mut output, self.fragments(), false);
        output.push('}');
        output
    }

    pub fn read(&self, key: ApplicationKey, row: Option<&[u16]>) -> Option<String> {
        if row.is_some() && matches!(key, ApplicationKey::Config) {
            return None;
        }
        let entry = self.fields.get(&key.name())?;
        let Some(id) = row else {
            return Some(entry.json().to_owned());
        };
        let Value::Object(table) = &entry.data else {
            return None;
        };
        table.get_units(id).map(wire)
    }

    pub fn select(&self, key: ApplicationKey, row: Option<Key>) -> Option<FieldEdit> {
        if row.is_some() && matches!(key, ApplicationKey::Config) {
            return None;
        }
        Some(FieldEdit {
            key,
            row,
            expected: Arc::clone(&self.revisions[key as usize]),
        })
    }

    /// Serialization can reenter the application. Commit only the previously
    /// selected key, after checking its original revision and the entire value.
    pub fn patch(&mut self, edit: FieldEdit, json: Option<&str>) -> Result<(), &'static str> {
        if !self.current(&edit) {
            return Err("Application field changed during edit");
        }
        // Account for the document root and, for a row, its enclosing table.
        let depth = super::MAX_DEPTH - 1 - usize::from(edit.row.is_some());
        let value = json.map(|raw| decode_object(raw, depth)).transpose()?;
        match (edit.row, value) {
            (Some(id), value) => self.change_row(edit.key, id, value)?,
            (None, Some(value)) => {
                self.fields
                    .insert(edit.key.name(), Arc::new(Entry::new(value)));
            }
            (None, None) => return Err("Expected an application object"),
        }
        self.advance(edit.key);
        Ok(())
    }

    fn change_row(
        &mut self,
        key: ApplicationKey,
        id: Key,
        value: Option<Value>,
    ) -> Result<(), &'static str> {
        let name = key.name();
        if value.is_none() && !self.fields.contains_key(&name) {
            return Ok(());
        }
        let entry = self
            .fields
            .entry(name)
            .or_insert_with(|| Arc::new(Entry::new(Value::Null)));
        let record = Arc::make_mut(entry);
        if !js_json::truthy(&record.data) {
            if value.is_none() {
                return Ok(());
            }
            record.data = Value::Object(Object::default());
        }
        let Value::Object(table) = &mut record.data else {
            return Err("Invalid stored schedule table");
        };
        match value {
            Some(row) => table.insert(id, row),
            None => {
                table.remove(&id);
            }
        }
        record.encoded.take();
        Ok(())
    }

    fn advance(&mut self, key: ApplicationKey) {
        self.revisions[key as usize] = Arc::new(());
    }

    fn current(&self, edit: &FieldEdit) -> bool {
        Arc::ptr_eq(&self.revisions[edit.key as usize], &edit.expected)
    }
}

fn decode_object(json: &str, depth: usize) -> Result<Value, &'static str> {
    match js_json::parse_unique(json, depth) {
        Ok(value @ Value::Object(_)) => Ok(value),
        _ => Err("Expected an unambiguous application object"),
    }
}

pub enum FieldGroup {
    Configuration,
    Watcher,
}

impl FieldGroup {
    fn keys(&self) -> &'static [ApplicationKey] {
        match self {
            Self::Configuration => &[ApplicationKey::Config],
            Self::Watcher => &[ApplicationKey::Jobs, ApplicationKey::Runs],
        }
    }
}

pub struct FieldCheckpoint {
    origin: Arc<()>,
    saved: Vec<(ApplicationKey, Option<Arc<Entry>>)>,
}

pub struct FieldRollback {
    saved: Vec<(FieldEdit, Option<Arc<Entry>>)>,
}

impl ApplicationFields {
    pub(super) fn watcher_records(&self) -> Object {
        let mut retained = Object::default();
        for &key in FieldGroup::Watcher.keys() {
            let name = key.name();
            if let Some(entry) = self.fields.get(&name) {
                retained.insert(name, entry.data.clone());
            }
        }
        retained
    }

    /// Only the affected fields participate in a checked publication. Keep
    /// their old allocations until the outcome is known.
    pub fn checkpoint(&self, group: FieldGroup) -> FieldCheckpoint {
        let saved = group
            .keys()
            .iter()
            .map(|&key| (key, self.fields.get(&key.name()).cloned()))
            .collect();
        FieldCheckpoint {
            origin: Arc::clone(&self.origin),
            saved,
        }
    }

    pub fn seal(&self, checkpoint: FieldCheckpoint) -> Option<FieldRollback> {
        if !Arc::ptr_eq(&self.origin, &checkpoint.origin) {
            return None;
        }
        let saved = checkpoint
            .saved
            .into_iter()
            .map(|(key, old)| Some((self.select(key, None)?, old)))
            .collect::<Option<_>>()?;
        Some(FieldRollback { saved })
    }

    /// Refuse the complete rollback if a later edit changed either table.
    /// Never restore a prior revision token along with the original bytes.
    pub fn rollback(&mut self, rollback: FieldRollback) -> bool {
        if !rollback.saved.iter().all(|(edit, _)| self.current(edit)) {
            return false;
        }
        for (edit, previous) in rollback.saved {
            match previous {
                Some(entry) => {
                    self.fields.insert(edit.key.name(), entry);
                }
                None => {
                    self.fields.shift_remove(&edit.key.name());
                }
            }
            self.advance(edit.key);
        }
        true
    }
}
