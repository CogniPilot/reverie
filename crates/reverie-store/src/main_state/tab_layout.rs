//! Checked layout records for the Office's saved session state.
mod edit;
mod import;
mod legacy_edit;
mod legacy_rank;
mod placement;
mod publication;
mod reconcile;
pub mod state;
pub use edit::{review_edit, stage_layout_version};
pub use import::prepare_owner_layout;
pub use legacy_edit::prepare_legacy_order;
pub use legacy_rank::rank_sessions;
pub use placement::{follow_parent, move_tab, place_created_tab};
pub use publication::preview_order;
pub use reconcile::{materialize_orphans, reconcile};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::chat_message::trim;
use std::collections::HashSet;

pub const MAX_GROUPS: u32 = 32;
pub const MAX_NAME_UNITS: u32 = 60;
pub const MAX_REFS: u32 = 512;
const MAX_LAYOUT_VERSION: u64 = 9_007_199_254_740_991;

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

fn version(input: &Object) -> LayoutResult<u64> {
    if let Some(Value::Number(value)) = input.get("version")
        && let Some(version) = safe_version(*value)
    {
        return Ok(version);
    }
    Err("layout.version must be a non-negative safe integer".into())
}

fn safe_version(value: f64) -> Option<u64> {
    if (0.0..=MAX_LAYOUT_VERSION as f64).contains(&value) && value.fract() == 0.0 {
        Some(value as u64)
    } else {
        None
    }
}

fn object<'a>(input: &'a Value, label: &str) -> LayoutResult<&'a Object> {
    match input {
        Value::Object(row) => Ok(row),
        _ => Err(format!("{label} must be an object")),
    }
}

struct Refs {
    seen: Option<HashSet<RefKey>>,
    count: usize,
}

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Kind {
    Session,
    Webview,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Webview => "webview",
        }
    }
}

#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct RefKey {
    kind: Kind,
    id: Vec<u16>,
}

#[derive(Clone)]
struct TabRef {
    key: RefKey,
    placement: Placement,
    focus: bool,
}

#[derive(Clone, PartialEq)]
enum Placement {
    Inherited,
    Manual,
    NewlyManual,
}

impl TabRef {
    fn make_manual(&mut self) {
        if self.placement == Placement::Inherited {
            self.placement = Placement::NewlyManual;
        }
    }

    fn wire(self) -> Value {
        let mut row = Object::default();
        row.set(
            "kind",
            Value::String(self.key.kind.name().encode_utf16().collect()),
        );
        row.set("id", Value::String(self.key.id));
        if self.placement == Placement::Manual {
            write_manual_placement(&mut row);
        }
        if self.focus {
            row.set("focus", Value::Bool(true));
        }
        // Older reconciliation appended newly added placement after existing focus.
        if self.placement == Placement::NewlyManual {
            write_manual_placement(&mut row);
        }
        Value::Object(row)
    }
}

fn write_manual_placement(row: &mut Object) {
    row.set(
        "placement",
        Value::String("manual".encode_utf16().collect()),
    );
}

#[derive(Clone)]
struct Group {
    id: Vec<u16>,
    name: Value,
    refs: Vec<TabRef>,
}

impl Group {
    fn wire(self) -> Value {
        let mut row = Object::default();
        row.set("id", Value::String(self.id));
        row.set("name", self.name);
        row.set("refs", wire_refs(self.refs));
        Value::Object(row)
    }
}

#[derive(Clone)]
struct Layout {
    version: u64,
    groups: Vec<Group>,
    ungrouped: Vec<TabRef>,
    updated_at: Vec<u16>,
}

impl Layout {
    fn containers(&self) -> impl Iterator<Item = &[TabRef]> {
        self.groups
            .iter()
            .map(|group| group.refs.as_slice())
            .chain(std::iter::once(self.ungrouped.as_slice()))
    }

    fn containers_mut(&mut self) -> impl Iterator<Item = &mut Vec<TabRef>> {
        self.groups
            .iter_mut()
            .map(|group| &mut group.refs)
            .chain(std::iter::once(&mut self.ungrouped))
    }

    fn wire(self) -> Value {
        let mut row = Object::default();
        row.set("version", Value::Number(self.version as f64));
        row.set(
            "groups",
            Value::Array(self.groups.into_iter().map(Group::wire).collect()),
        );
        row.set("ungrouped", wire_refs(self.ungrouped));
        row.set("updatedAt", Value::String(self.updated_at));
        Value::Object(row)
    }
}

fn wire_refs(refs: Vec<TabRef>) -> Value {
    Value::Array(refs.into_iter().map(TabRef::wire).collect())
}

impl Refs {
    fn parse(&mut self, items: &[Value], label: &str) -> LayoutResult<Vec<TabRef>> {
        self.count = self.count.saturating_add(items.len());
        if self.count > MAX_REFS as usize {
            return Err(format!("layout cannot contain more than {MAX_REFS} refs"));
        }
        let refs = items
            .iter()
            .enumerate()
            .map(|(index, row)| self.parse_ref(row, &format!("{label}[{index}]")));
        refs.collect()
    }

    fn parse_ref(&mut self, input: &Value, label: &str) -> LayoutResult<TabRef> {
        let input = object(input, label)?;
        let key = ref_key(input, label)?;
        let placement = if matches_literal(
            input.get("placement"),
            "manual",
            &format!("{label}.placement"),
        )? {
            Placement::Manual
        } else {
            Placement::Inherited
        };
        let focus = match input.get("focus") {
            None => false,
            Some(Value::Bool(true)) => true,
            _ => return Err(format!("{label}.focus must be true when present")),
        };
        if let Some(seen) = &mut self.seen
            && !seen.insert(key.clone())
        {
            return Err(format!(
                "duplicate ref: {}:{}",
                key.kind.name(),
                String::from_utf16_lossy(&key.id)
            ));
        }
        Ok(TabRef {
            key,
            placement,
            focus,
        })
    }
}

fn matches_literal(value: Option<&Value>, literal: &str, label: &str) -> LayoutResult<bool> {
    match value {
        None => Ok(false),
        Some(Value::String(units)) if units.iter().copied().eq(literal.encode_utf16()) => Ok(true),
        _ => Err(format!("{label} must be {literal} when present")),
    }
}

fn ref_key(input: &Object, label: &str) -> LayoutResult<RefKey> {
    Ok(RefKey {
        kind: ref_kind(input, label)?,
        id: text(input, "id", &format!("{label}.id"))?.to_vec(),
    })
}

fn ref_kind(input: &Object, label: &str) -> LayoutResult<Kind> {
    let Some(Value::String(units)) = input.get("kind") else {
        return Err(format!("{label}.kind must be session or webview"));
    };
    if units.iter().copied().eq("session".encode_utf16()) {
        Ok(Kind::Session)
    } else if units.iter().copied().eq("webview".encode_utf16()) {
        Ok(Kind::Webview)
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
) -> LayoutResult<Group> {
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
    Ok(Group {
        id: id.to_vec(),
        name,
        refs: refs.parse(array(input, "refs", &refs_label)?, &refs_label)?,
    })
}

/// Project one saved or submitted layout into the supported wire record.
/// Legacy duplicate refs can be read for repair before their owner normalizes them.
pub fn validate(json: &str, repair_duplicates: bool) -> LayoutResult<String> {
    Ok(state::wire(&read_layout(json, repair_duplicates)?.wire()))
}

fn validate_value(input: &Value, repair_duplicates: bool) -> LayoutResult<Value> {
    parse_layout(input, repair_duplicates).map(Layout::wire)
}

fn parse_layout(input: &Value, repair_duplicates: bool) -> LayoutResult<Layout> {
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
    Ok(Layout {
        version,
        groups,
        ungrouped: refs.parse(ungrouped, "layout.ungrouped")?,
        updated_at: updated_at.to_vec(),
    })
}

fn read_layout(json: &str, repair_duplicates: bool) -> LayoutResult<Layout> {
    let json = js_json::parse(json, 128).map_err(|_| "layout must be a JSON object")?;
    parse_layout(&json, repair_duplicates)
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
