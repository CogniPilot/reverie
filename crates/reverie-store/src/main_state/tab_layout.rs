//! Checked layout records for the Office's saved session state.
pub mod state;
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::chat_message::trim;
use std::collections::HashSet;

pub const MAX_GROUPS: u32 = 32;
pub const MAX_NAME_UNITS: u32 = 60;
pub const MAX_REFS: u32 = 512;

type LayoutResult<T> = Result<T, String>;

fn array<'a>(value: &'a Object, key: &str, label: &str) -> LayoutResult<&'a [Value]> {
    match value.get(key) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(format!("{label} must be an array")),
    }
}

fn text<'a>(value: &'a Object, key: &str, label: &str) -> LayoutResult<&'a [u16]> {
    match value.get(key) {
        Some(Value::String(units)) if !units.is_empty() => Ok(units),
        _ => Err(format!("{label} must be a non-empty string")),
    }
}

fn version(input: &Object) -> LayoutResult<f64> {
    match input.get("version") {
        Some(Value::Number(n))
            if (0.0..=9_007_199_254_740_991.0).contains(n) && n.fract() == 0.0 =>
        {
            Ok(*n)
        }
        _ => Err("layout.version must be a non-negative safe integer".into()),
    }
}

fn object<'a>(input: &'a Value, label: &str) -> LayoutResult<&'a Object> {
    match input {
        Value::Object(row) => Ok(row),
        _ => Err(format!("{label} must be an object")),
    }
}

struct Refs {
    seen: Option<HashSet<(&'static str, Vec<u16>)>>,
    count: usize,
}

impl Refs {
    fn parse(&mut self, items: &[Value], label: &str) -> LayoutResult<Value> {
        self.count = self.count.saturating_add(items.len());
        if self.count > MAX_REFS as usize {
            return Err(format!("layout cannot contain more than {MAX_REFS} refs"));
        }
        let refs = items
            .iter()
            .enumerate()
            .map(|(index, row)| self.parse_ref(row, &format!("{label}[{index}]")));
        refs.collect::<LayoutResult<Vec<_>>>().map(Value::Array)
    }

    fn parse_ref(&mut self, input: &Value, label: &str) -> LayoutResult<Value> {
        let input = object(input, label)?;
        let kind = ref_kind(input, label)?;
        let id = text(input, "id", &format!("{label}.id"))?;
        let placement = matches_literal(
            input.get("placement"),
            "manual",
            &format!("{label}.placement"),
        )?;
        let focus = match input.get("focus") {
            None => false,
            Some(Value::Bool(true)) => true,
            _ => return Err(format!("{label}.focus must be true when present")),
        };
        if let Some(seen) = &mut self.seen
            && !seen.insert((kind, id.to_vec()))
        {
            return Err(format!(
                "duplicate ref: {kind}:{}",
                String::from_utf16_lossy(id)
            ));
        }
        let mut row = Object::default();
        row.set("kind", Value::String(kind.encode_utf16().collect()));
        row.set("id", Value::String(id.to_vec()));
        if placement {
            row.set(
                "placement",
                Value::String("manual".encode_utf16().collect()),
            );
        }
        if focus {
            row.set("focus", Value::Bool(true));
        }
        Ok(Value::Object(row))
    }
}

fn matches_literal(value: Option<&Value>, literal: &str, label: &str) -> LayoutResult<bool> {
    match value {
        None => Ok(false),
        Some(Value::String(units)) if units.iter().copied().eq(literal.encode_utf16()) => Ok(true),
        _ => Err(format!("{label} must be {literal} when present")),
    }
}

fn ref_kind(input: &Object, label: &str) -> LayoutResult<&'static str> {
    let Some(Value::String(units)) = input.get("kind") else {
        return Err(format!("{label}.kind must be session or webview"));
    };
    if units.iter().copied().eq("session".encode_utf16()) {
        Ok("session")
    } else if units.iter().copied().eq("webview".encode_utf16()) {
        Ok("webview")
    } else {
        Err(format!("{label}.kind must be session or webview"))
    }
}

fn group_name(input: &Object, label: &str) -> LayoutResult<Value> {
    let Some(Value::String(units)) = input.get("name") else {
        return Err(format!("{label}.name must be a string"));
    };
    let name = trim(units);
    if !(1..=MAX_NAME_UNITS as usize).contains(&name.len()) {
        return Err(format!(
            "{label}.name must be 1-{MAX_NAME_UNITS} trimmed characters"
        ));
    }
    Ok(Value::String(name.to_vec()))
}

fn group(
    input: &Value,
    index: usize,
    ids: &mut HashSet<Vec<u16>>,
    refs: &mut Refs,
) -> LayoutResult<Value> {
    let label = format!("layout.groups[{index}]");
    let input = object(input, &label)?;
    let id = text(input, "id", &format!("{label}.id"))?;
    if !ids.insert(id.to_vec()) {
        return Err(format!(
            "duplicate group id: {}",
            String::from_utf16_lossy(id)
        ));
    }
    let name = group_name(input, &label)?;
    let refs_label = format!("{label}.refs");
    let mut result = Object::default();
    result.set("id", Value::String(id.to_vec()));
    result.set("name", name);
    result.set(
        "refs",
        refs.parse(array(input, "refs", &refs_label)?, &refs_label)?,
    );
    Ok(Value::Object(result))
}

/// Project one saved or submitted layout into the supported wire record.
/// Legacy duplicate refs can be read for repair before their owner normalizes them.
pub fn validate(json: &str, repair_duplicates: bool) -> LayoutResult<String> {
    let json = js_json::parse(json, 128).map_err(|_| "layout must be a JSON object")?;
    Ok(state::wire(&validate_value(&json, repair_duplicates)?))
}

fn validate_value(input: &Value, repair_duplicates: bool) -> LayoutResult<Value> {
    let input = object(input, "layout")?;
    let version = version(input)?;
    let groups = array(input, "groups", "layout.groups")?;
    if groups.len() > MAX_GROUPS as usize {
        return Err(format!("layout.groups cannot exceed {MAX_GROUPS}"));
    }
    let ungrouped = array(input, "ungrouped", "layout.ungrouped")?;
    let updated_at = text(input, "updatedAt", "layout.updatedAt")?;
    let mut ids = HashSet::new();
    let mut refs = Refs {
        seen: (!repair_duplicates).then(HashSet::new),
        count: ungrouped.len(),
    };
    let groups = groups
        .iter()
        .enumerate()
        .map(|(index, row)| group(row, index, &mut ids, &mut refs))
        .collect::<LayoutResult<Vec<_>>>()?;
    refs.count -= ungrouped.len();
    let mut output = Object::default();
    output.set("version", Value::Number(version));
    output.set("groups", Value::Array(groups));
    output.set("ungrouped", refs.parse(ungrouped, "layout.ungrouped")?);
    output.set("updatedAt", Value::String(updated_at.to_vec()));
    Ok(Value::Object(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_tab_names_and_ids_as_exact_utf16_through_repair() {
        let json = r#"{"version":0,"groups":[{"id":"g","name":"  \ud800 ","refs":[{"kind":"session","id":"\ud801","placement":"manual","focus":true}]}],"ungrouped":[{"kind":"session","id":"\ud801"}],"updatedAt":"now"}"#;
        assert!(validate(json, false).unwrap_err().contains("duplicate ref"));
        assert_eq!(
            validate(json, true).unwrap(),
            r#"{"version":0,"groups":[{"id":"g","name":"\ud800","refs":[{"kind":"session","id":"\ud801","placement":"manual","focus":true}]}],"ungrouped":[{"kind":"session","id":"\ud801"}],"updatedAt":"now"}"#
        );
    }
}
