//! Bind surviving-pane restore configuration to the saved session incarnation.
use super::{SessionFragments, read_row, text_field, unique_fields};
use crate::office_sessions::restore;
use reverie_contracts::js_json::{self, Value};
use serde_json::value::RawValue;
use std::sync::Arc;

pub struct SavedPaneRestore {
    id: Vec<u16>,
    owner: Option<Vec<u16>>,
    original: Option<Arc<RawValue>>,
    config: String,
    origin: Arc<()>,
}

impl SavedPaneRestore {
    pub fn id(&self) -> &[u16] {
        &self.id
    }

    pub fn owner(&self) -> Option<&[u16]> {
        self.owner.as_deref()
    }

    pub fn config(&self) -> &str {
        &self.config
    }

    pub fn saved(&self) -> Option<&str> {
        self.original.as_deref().map(RawValue::get)
    }

    pub fn current(&self, sessions: &SessionFragments) -> bool {
        if !Arc::ptr_eq(&self.origin, &sessions.origin) {
            return false;
        }
        match (&self.original, sessions.rows.get(&self.id)) {
            (Some(original), Some(current)) => Arc::ptr_eq(original, current),
            (None, None) => true,
            _ => false,
        }
    }
}

impl SessionFragments {
    pub fn plan_surviving_pane(
        &self,
        id: Vec<u16>,
        mux: &str,
        nested_resume: bool,
    ) -> Result<Option<SavedPaneRestore>, &'static str> {
        let mux = read_row(mux)?;
        if text_field(&mux, "sessionId") != Some(id.as_slice()) {
            return Err("The surviving pane session identity changed");
        }
        let original = self.rows.get(&id).cloned();
        let owner = match mux.get("owner") {
            Some(Value::String(name)) if !name.is_empty() => Some(name.as_slice()),
            None | Some(Value::Null) => None,
            _ => return Err("Invalid surviving pane owner"),
        };
        let saved = original
            .as_deref()
            .map(RawValue::get)
            .filter(|wire| *wire != "null")
            .map(|wire| {
                unique_fields(wire).ok_or("Ambiguous saved session record")?;
                let row = read_row(wire)?;
                // Older mux registries can lack an owner. Preserve the saved
                // assignment in that case, without letting a new one override it.
                restore::verify_scope(&row, &id, owner.or_else(|| text_field(&row, "owner")))?;
                Ok::<_, &'static str>(row)
            })
            .transpose()?
            .unwrap_or_default();
        Ok(
            restore::surviving_pane(&mux, &saved, nested_resume).map(|config| {
                let mut wire = String::new();
                let owner = text_field(&config, "owner").map(<[u16]>::to_vec);
                js_json::stringify(&Value::Object(config), &mut wire);
                SavedPaneRestore {
                    id,
                    owner,
                    original,
                    config: wire,
                    origin: Arc::clone(&self.origin),
                }
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_the_saved_row_with_identical_bytes_invalidates_the_restore() {
        let mut sessions = SessionFragments::default();
        let id: Vec<_> = "pane".encode_utf16().collect();
        let saved = r#"{"id":"pane","name":"Stored name","owner":"owner"}"#;
        let mux = r#"{"sessionId":"pane","name":"Old name","mode":"shell"}"#;
        sessions.set(id.clone(), saved.into()).unwrap();
        let planned = sessions
            .plan_surviving_pane(id.clone(), mux, false)
            .unwrap()
            .unwrap();
        assert_eq!(planned.saved(), Some(saved));
        assert_eq!(
            text_field(&read_row(planned.config()).unwrap(), "name"),
            Some("Stored name".encode_utf16().collect::<Vec<_>>().as_slice())
        );
        assert!(planned.current(&sessions));
        sessions.set(id, saved.into()).unwrap();
        assert!(!planned.current(&sessions));
    }

    #[test]
    fn disputed_records_cannot_supply_private_pane_settings() {
        let mut sessions = SessionFragments::default();
        let id: Vec<_> = "pane".encode_utf16().collect();
        let mux = r#"{"sessionId":"pane","owner":"current","mode":"shell"}"#;
        for saved in [
            r#"{"id":"other","owner":"current"}"#,
            r#"{"id":"pane","owner":"other"}"#,
            r#"{"id":"pane","owner":42}"#,
            r#"{"id":"pane","owner":null}"#,
            r#"{"id":"pane"}"#,
            r#"{"owner":"other","owner":"current"}"#,
        ] {
            sessions.set(id.clone(), saved.into()).unwrap();
            assert!(
                sessions
                    .plan_surviving_pane(id.clone(), mux, false)
                    .is_err()
            );
            assert_eq!(sessions.get(&id), Some(saved));
        }
    }

    #[test]
    fn legacy_rows_can_omit_the_embedded_id_and_the_mux_owner() {
        let mut sessions = SessionFragments::default();
        let id: Vec<_> = "pane".encode_utf16().collect();
        let saved = r#"{"owner":"current","name":"Original name"}"#;
        sessions.set(id.clone(), saved.into()).unwrap();
        for mux in [
            r#"{"sessionId":"pane","mode":"shell"}"#,
            r#"{"sessionId":"pane","owner":null,"mode":"shell"}"#,
        ] {
            let plan = sessions
                .plan_surviving_pane(id.clone(), mux, false)
                .unwrap()
                .unwrap();
            assert_eq!(plan.saved(), Some(saved));
            assert_eq!(
                plan.owner(),
                Some("current".encode_utf16().collect::<Vec<_>>().as_slice())
            );
            assert_eq!(
                text_field(&read_row(plan.config()).unwrap(), "owner"),
                Some("current".encode_utf16().collect::<Vec<_>>().as_slice())
            );
        }
    }

    #[test]
    fn an_empty_saved_row_is_still_scoped_to_its_origin_store() {
        let original = SessionFragments::default();
        let other = SessionFragments::default();
        let id = "pane".encode_utf16().collect();
        let mux = r#"{"sessionId":"pane","name":"Old name","mode":"shell"}"#;
        let planned = original
            .plan_surviving_pane(id, mux, false)
            .unwrap()
            .unwrap();
        assert!(planned.saved().is_none());
        assert!(planned.current(&original));
        assert!(!planned.current(&other));
    }
}
