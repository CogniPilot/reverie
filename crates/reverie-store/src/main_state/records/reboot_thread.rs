//! A reboot history scan can update only the exact saved row that requested it.
use super::{SessionFragments, read_row, text_field};
use reverie_contracts::{
    js_json::{self, Value},
    native_thread,
};
use serde_json::value::RawValue;
use std::sync::Arc;

pub struct SavedCodexThreadRepair {
    id: Vec<u16>,
    profile: Option<Vec<u16>>,
    original: Arc<RawValue>,
    origin: Arc<()>,
}

impl SavedCodexThreadRepair {
    pub fn id(&self) -> &[u16] {
        &self.id
    }

    pub fn profile(&self) -> Option<&[u16]> {
        self.profile.as_deref()
    }
}

impl SessionFragments {
    pub fn capture_codex_thread_repair(
        &self,
        id: Vec<u16>,
    ) -> Result<Option<SavedCodexThreadRepair>, &'static str> {
        let Some(original) = self.rows.get(&id) else {
            return Ok(None);
        };
        let row = read_row(original.get())?;
        if text_field(&row, "id") != Some(id.as_slice()) {
            return Ok(None);
        }
        let profile = match row.get("subscriptionProfile") {
            Some(Value::Object(profile)) => match profile.get("id") {
                Some(Value::String(id)) => Some(id.clone()),
                None | Some(Value::Null) => None,
                _ => return Ok(None),
            },
            _ => None,
        };
        Ok(Some(SavedCodexThreadRepair {
            id,
            profile,
            original: Arc::clone(original),
            origin: Arc::clone(&self.origin),
        }))
    }

    pub fn commit_codex_thread_repair(
        &mut self,
        observed: &SavedCodexThreadRepair,
        profile: Option<&[u16]>,
        thread: &[u16],
    ) -> Result<bool, &'static str> {
        if thread.is_empty()
            || observed.profile() != profile
            || !Arc::ptr_eq(&observed.origin, &self.origin)
        {
            return Ok(false);
        }
        let Some(row) = self
            .rows
            .get_mut(&observed.id)
            .filter(|row| Arc::ptr_eq(row, &observed.original))
        else {
            return Ok(false);
        };
        let mut state = read_row(row.get())?;
        native_thread::set_nested_resume(&mut state, thread);
        let mut wire = String::new();
        js_json::stringify(&Value::Object(state), &mut wire);
        if wire == row.get() {
            return Ok(false);
        }
        *row = Arc::from(
            RawValue::from_string(wire).map_err(|_| "Saved Codex thread could not be stored")?,
        );
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_requires_the_same_saved_incarnation_and_provider_profile() {
        let mut sessions = SessionFragments::default();
        let id: Vec<_> = "codex-seat".encode_utf16().collect();
        let profile: Vec<_> = "account-a".encode_utf16().collect();
        let thread: Vec<_> = "observed-thread".encode_utf16().collect();
        let saved = r#"{"id":"codex-seat","owner":"owner","subscriptionProfile":{"id":"account-a"},"codexConfig":{"resumeSessionId":"old","legacy":{"value":"kept"}},"legacyFlag":true}"#;
        sessions.set(id.clone(), saved.into()).unwrap();
        let repair = sessions
            .capture_codex_thread_repair(id.clone())
            .unwrap()
            .unwrap();
        assert_eq!(repair.profile(), Some(profile.as_slice()));
        assert!(
            !sessions
                .commit_codex_thread_repair(&repair, None, &thread)
                .unwrap()
        );

        sessions.set(id.clone(), saved.into()).unwrap();
        assert!(
            !sessions
                .commit_codex_thread_repair(&repair, Some(&profile), &thread)
                .unwrap()
        );
        let repair = sessions
            .capture_codex_thread_repair(id.clone())
            .unwrap()
            .unwrap();
        assert!(
            sessions
                .commit_codex_thread_repair(&repair, Some(&profile), &thread)
                .unwrap()
        );
        assert_eq!(
            sessions.get(&id).unwrap(),
            saved.replace(
                r#""resumeSessionId":"old""#,
                r#""resumeSessionId":"observed-thread""#
            ),
        );
    }
}
