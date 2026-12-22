use super::{INVALID, Result, encode_component};
use clap::Subcommand;
use reverie_contracts::js_json;
use serde::Deserialize;
use serde_json::value::RawValue;

pub(crate) mod brief;

#[derive(Subcommand)]
pub(super) enum Action {
    /// Read the bounded memory brief for the authenticated employee.
    Brief {
        /// Render the harness JSON for a SessionStart hook.
        #[arg(long, value_enum)]
        hook_event: Option<brief::Hook>,
    },
    /// Read one page of journal entries for an employee in this office.
    Show {
        /// The full employee ID shown by the Company directory.
        employee_id: String,
        /// Continue with entries older than this entry ID.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=9_007_199_254_740_991))]
        before: Option<u64>,
    },
}

pub(super) fn path(action: &Action) -> Result<String> {
    let Action::Show {
        employee_id,
        before,
    } = action
    else {
        return Err(INVALID);
    };
    if !(1..=100).contains(&employee_id.encode_utf16().count()) || employee_id.contains('/') {
        return Err((
            "invalid_employee_id",
            "Use a full employee ID from the Company directory",
        ));
    }
    let mut path = String::from("/api/company/employees/");
    encode_component(&mut path, employee_id);
    path.push_str("/journal");
    if let Some(before) = before {
        path.push_str(&format!("?before={before}"));
    }
    Ok(path)
}

#[derive(Deserialize)]
struct Reply {
    success: bool,
    data: Box<RawValue>,
}

#[derive(Deserialize)]
struct Page {
    entries: Vec<Entry>,
    more: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    entry_id: u64,
    room_id: String,
    committed_at: String,
    text: Box<RawValue>,
}

pub(super) fn report(raw: &str) -> Result<(String, String)> {
    let Reply {
        success: true,
        data,
    } = serde_json::from_str(raw).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let page: Page = serde_json::from_str(data.get()).map_err(|_| INVALID)?;
    let mut lines = Vec::new();
    for row in &page.entries {
        let Ok(js_json::Value::String(text)) = js_json::parse(row.text.get(), 1) else {
            return Err(INVALID);
        };
        lines.push(format!(
            "#{} · {} · {:?}\n{:?}",
            row.entry_id,
            row.committed_at,
            row.room_id,
            String::from_utf16_lossy(&text)
        ));
    }
    if lines.is_empty() {
        lines.push("No journal entries on this page.".into());
    }
    if page.more {
        let last = page.entries.last().ok_or(INVALID)?;
        lines.push(format!("Next page  --before {}", last.entry_id));
    }
    Ok((data.get().to_owned(), lines.join("\n\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_journal_keeps_the_api_data_and_prints_the_next_cursor() {
        let raw = r#"{"success":true,"data":{"entries":[{"entryId":42,"roomId":"room","committedAt":"2026-12-01T00:00:00.000Z","text":"Keystone\ud800","sources":[]}],"more":true}}"#;
        let (data, label) = report(raw).unwrap();
        assert!(data.contains(r#""text":"Keystone\ud800""#));
        assert!(label.contains("Keystone�"));
        assert!(label.ends_with("Next page  --before 42"));
        assert_eq!(
            path(&Action::Show {
                employee_id: "A B?".into(),
                before: Some(42)
            })
            .unwrap(),
            "/api/company/employees/A%20B%3F/journal?before=42"
        );
    }
}
