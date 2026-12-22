//! Display the allocation view returned by the Office API.
use super::{INVALID, Result};
use reverie_contracts::js_json::{self, Value};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{collections::HashMap, fmt::Write};

#[derive(Deserialize)]
struct Reply<'a> {
    success: bool,
    #[serde(borrow)]
    data: &'a RawValue,
}

#[derive(Deserialize)]
struct View<'a> {
    #[serde(borrow)]
    accounts: Vec<Account<'a>>,
    #[serde(borrow)]
    employees: Vec<Employee<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account<'a> {
    #[serde(borrow)]
    id: &'a RawValue,
    #[serde(borrow)]
    session_ids: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Employee<'a> {
    #[serde(borrow)]
    name: Option<&'a RawValue>,
    #[serde(borrow)]
    session_id: Option<&'a RawValue>,
}

pub(super) fn report(wire: &str) -> Result<(String, String)> {
    let reply: Reply<'_> = serde_json::from_str(wire).map_err(|_| INVALID)?;
    if !reply.success {
        return Err(INVALID);
    }
    let view: View<'_> = serde_json::from_str(reply.data.get()).map_err(|_| INVALID)?;
    let names: HashMap<_, _> = view
        .employees
        .into_iter()
        .filter_map(|employee| units(employee.session_id?).zip(units(employee.name?)))
        .collect();
    let mut text = String::new();
    for account in view.accounts {
        append_account(&mut text, account, &names)?;
    }
    if text.is_empty() {
        text.push_str("No plans found");
    }
    Ok((reply.data.get().to_owned(), text))
}

fn append_account(
    out: &mut String,
    account: Account<'_>,
    names: &HashMap<Vec<u16>, Vec<u16>>,
) -> Result<()> {
    let id = String::from_utf16_lossy(&units(account.id).ok_or(INVALID)?);
    let _ = writeln!(out, "{id:?} ({} assigned)", account.session_ids.len());
    for session in account.session_ids {
        let id = units(session).ok_or(INVALID)?;
        let display = String::from_utf16_lossy(&id);
        if let Some(name) = names.get(&id) {
            let name = String::from_utf16_lossy(name);
            let _ = writeln!(out, "  {name:?} ({display:?})");
        } else {
            let _ = writeln!(out, "  {display:?}");
        }
    }
    Ok(())
}

fn units(value: &RawValue) -> Option<Vec<u16>> {
    let Value::String(text) = js_json::parse(value.get(), 1).ok()? else {
        return None;
    };
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::report;
    use crate::{Action, Args, Plans, office_read_path};
    use clap::Parser;

    #[test]
    fn reads_the_owner_view_and_preserves_wire_json() {
        let args =
            Args::try_parse_from(["reverie", "plans", "allocations", "--session-stdin"]).unwrap();
        assert!(matches!(
            args.command,
            Action::Plans {
                command: Some(Plans::Allocations)
            }
        ));
        assert_eq!(
            office_read_path(&args.command, false, false).unwrap(),
            "/api/plans/allocations"
        );
        let (json, display) = report(
            r#"{"success":true,"data":{"accounts":[{"id":"team","sessionIds":["s1","s2"]}],"employees":[{"name":"Ada\ud800\u001b","sessionId":"s1"}]}}"#,
        )
        .unwrap();
        assert!(json.contains(r#""name":"Ada\ud800\u001b""#));
        assert!(display.contains(r#""team" (2 assigned)"#));
        assert!(display.contains(r#"("s1")"#));
        assert!(display.contains(r#"  "s2""#));
        assert!(!display.contains('\u{1b}'));
    }
}
