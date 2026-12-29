//! Compose the native records, retaining historical order and opaque extension data.
use super::SessionFragments;
use crate::main_state::{ApplicationFields, tab_layout::state::Layouts, usage::UsageHistory};
use indexmap::IndexMap;
use reverie_contracts::provider_launch::{LaunchHistory, STATE_KEY};

enum Source {
    Application,
    Owned(Option<String>),
}

impl SessionFragments {
    /// Bind the private launch table, layouts and counters directly. Reject a
    /// second owner even when the corresponding native field is currently absent.
    pub fn snapshot(
        &self,
        metadata: &ApplicationFields,
        launches: &LaunchHistory,
        usage: &UsageHistory,
        layouts: &Layouts,
    ) -> Option<String> {
        let mut fields = metadata.fragments();
        if fields.contains_key(&"sessions".encode_utf16().collect::<Vec<_>>()) {
            return None;
        }
        let mut ordered = IndexMap::new();
        let owners = [
            ("tasks", Source::Application),
            ("ralphLoop", Source::Application),
            ("config", Source::Application),
            (STATE_KEY, Source::Owned(Some(launches.clone().into_json()))),
            ("globalStats", Source::Owned(Some(usage.global()))),
            ("tokenStats", Source::Owned(usage.history())),
            ("cronJobs", Source::Application),
            ("cronJobRuns", Source::Application),
            ("sessionOrder", Source::Owned(layouts.order())),
            ("tabLayouts", Source::Owned(layouts.tabs())),
        ];
        for (name, source) in &owners {
            let key: Vec<_> = name.encode_utf16().collect();
            let value = match (source, fields.shift_remove(&key)) {
                (Source::Owned(_), Some(_)) => return None,
                (Source::Owned(native), None) => native.as_deref(),
                (Source::Application, value) => value,
            };
            if let Some(value) = value.filter(|raw| persisted(name, raw)) {
                ordered.insert(key, value);
            }
        }
        ordered.extend(fields);
        let mut output = String::from(r#"{"sessions":"#);
        self.write_records(&mut output);
        super::write_fields(&mut output, ordered, true);
        output.push('}');
        Some(output)
    }
}

// These optional fields historically used JS "value || undefined". Both
// senders supply canonical JSON, so no nested value needs decoding here.
fn persisted(name: &str, raw: &str) -> bool {
    !matches!(
        name,
        "globalStats" | "tokenStats" | "cronJobs" | "cronJobRuns" | "sessionOrder"
    ) || !matches!(raw, "null" | "false" | "0" | "\"\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::main_state::{InitialFile, MainStatePublication, StateStartup};
    use reverie_contracts::js_json::{self, Value};

    fn imported(source: &str) -> Option<ApplicationFields> {
        let Value::Object(fields) =
            js_json::parse_unique(source, crate::main_state::MAX_DEPTH).ok()?
        else {
            return None;
        };
        Some(ApplicationFields::from_import(fields))
    }

    #[test]
    fn preserves_the_original_wire_order_utf16_extensions_and_private_hold() {
        let wire = r#"{"sessions":{"1":{"name":"\ud801"}},"9":0,"tasks":{},"ralphLoop":null,"config":{},"__providerLaunchIntentsV1":{"version":1,"kind":"unconfirmed","rows":{}},"globalStats":{"extra":1},"tokenStats":{"days":{}},"cronJobs":{},"cronJobRuns":{},"sessionOrder":["1"],"tabLayouts":null,"\ud800":"kept","__proto__":{"nested":true}}"#;
        let startup = StateStartup::read(
            "{}",
            InitialFile::Present(wire.as_bytes().into()),
            || unreachable!(),
        )
        .unwrap();
        let mut writer = MainStatePublication::new("state.json".into());
        let loaded = writer.initialize(startup).unwrap();
        let launches = LaunchHistory::from_json(loaded.history.as_deref()).unwrap();
        assert!(!launches.observed());
        // With empty defaults the importer appends the completed config.
        // The saved document must still restore its original field order.
        assert_eq!(
            loaded.metadata.json(),
            r#"{"9":0,"tasks":{},"ralphLoop":null,"cronJobs":{},"cronJobRuns":{},"\ud800":"kept","__proto__":{"nested":true},"config":{}}"#
        );
        let saved =
            loaded
                .sessions
                .snapshot(&loaded.metadata, &launches, &loaded.usage, &loaded.layouts);
        assert_eq!(saved.as_deref(), Some(wire));
    }

    #[test]
    fn forbids_duplicate_and_native_keys_even_when_the_projection_is_empty() {
        let rows = SessionFragments::default();
        let launches = LaunchHistory::default();
        let usage = UsageHistory::read("{}", None).unwrap();
        let layouts = Layouts::default();
        for metadata in [
            r#"{"ses\u0073ions":{}}"#,
            r#"{"__providerLaunchIntentsV1":null}"#,
            r#"{"sessionOrder":[]}"#,
            r#"{"tabLayouts":{}}"#,
            r#"{"tokenStats":{}}"#,
            r#"{"globalStats":{}}"#,
            r#"{"config":{},"c\u006fnfig":{}}"#,
            r#"{"legacy":1,"legacy":2}"#,
            r#"{"config":42}{}"#,
            "[]",
        ] {
            assert!(
                imported(metadata)
                    .and_then(|fields| rows.snapshot(&fields, &launches, &usage, &layouts))
                    .is_none(),
                "{metadata}"
            );
        }
    }

    #[test]
    fn uses_the_legacy_omission_rules_and_preserves_unknown_false_values() {
        let rows = SessionFragments::default();
        let usage = UsageHistory::read("false", Some("null")).unwrap();
        let layouts = Layouts::read(Some("null"), Some("false")).unwrap();
        let saved = rows.snapshot(
            &imported(r#"{"keep":false,"cronJobRuns":null,"cronJobs":false,"7":3,"1":2}"#).unwrap(),
            &LaunchHistory::default(),
            &usage,
            &layouts,
        );
        assert_eq!(
            saved.as_deref(),
            Some(
                r#"{"sessions":{},"1":2,"7":3,"__providerLaunchIntentsV1":{"version":1,"kind":"observed","rows":{}},"tabLayouts":false,"keep":false}"#
            )
        );
    }
}
