//! Version and admission decisions for owner layout writes.
use super::{
    LayoutResult, MAX_LAYOUT_VERSION, RefKey, object, read_layout,
    reconcile::{read_facts, reconcile_layout},
    safe_version,
    state::wire,
    version,
};
use reverie_contracts::js_json::{self, Object, Value};

fn decision(status: &str, field: &str, value: Value) -> String {
    let mut result = Object::default();
    result.set("status", Value::String(status.encode_utf16().collect()));
    result.set(field, value);
    wire(&Value::Object(result))
}

fn invalid_ref(key: &RefKey) -> String {
    let mut subject = Object::default();
    subject.set(
        "kind",
        Value::String(key.kind.name().encode_utf16().collect()),
    );
    subject.set("id", Value::String(key.id.clone()));
    decision("unowned", "ref", Value::Object(subject))
}

/// Check the submitted base before validating its contents. A stale editor
/// receives the authoritative layout even if its proposed layout is malformed.
pub fn review_edit(
    current: &str,
    base: f64,
    desired: &str,
    metadata: &str,
) -> LayoutResult<String> {
    let current = js_json::parse(current, 128).map_err(|_| "layout must be a JSON object")?;
    let current_version = version(object(&current, "layout")?)?;
    if safe_version(base) != Some(current_version) {
        return Ok(decision("conflict", "layout", current));
    }
    let mut desired = read_layout(desired, false)?;
    let facts = read_facts(metadata)?;
    if let Some(tab) = desired
        .containers()
        .flatten()
        .find(|tab| !facts.get(&tab.key).is_some_and(Option::is_some))
    {
        return Ok(invalid_ref(&tab.key));
    }
    desired.version = current_version;
    reconcile_layout(&mut desired, &facts)?;
    Ok(decision("accepted", "layout", desired.wire()))
}

/// Prepare a canonical persisted layout. `None` represents a new owner layout.
pub fn stage_layout_version(
    base: Option<f64>,
    next: &str,
    updated_at: &[u16],
) -> LayoutResult<String> {
    let next_version = match base {
        None => 0,
        Some(base) => safe_version(base)
            .filter(|version| *version < MAX_LAYOUT_VERSION)
            .map(|version| version + 1)
            .ok_or("layout.version must be a non-negative safe integer")?,
    };
    let mut next = Object::spread(Some(
        &js_json::parse(next, 128).map_err(|_| "layout must be a JSON object")?,
    ));
    next.set("version", Value::Number(next_version as f64));
    next.set("updatedAt", Value::String(updated_at.to_vec()));
    let checked = super::validate_value(&Value::Object(next), false)?;
    Ok(wire(&checked))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURRENT: &str = r#"{"version":3,"groups":[],"ungrouped":[{"kind":"session","id":"owned"}],"updatedAt":"before"}"#;

    #[test]
    fn reports_stale_edits_before_decoding_the_proposed_layout() {
        assert_eq!(
            review_edit(CURRENT, 2.0, "{", "{").unwrap(),
            format!(r#"{{"status":"conflict","layout":{CURRENT}}}"#)
        );
    }

    #[test]
    fn checks_owner_and_visibility_and_preserves_exact_ref_ids() {
        let requested = r#"{"version":99,"groups":[],"ungrouped":[{"kind":"session","id":"\ud800"}],"updatedAt":"request"}"#;
        let metadata = r#"[
            {"kind":"session","id":"owned","ownerValid":true,"visible":true,"order":0},
            {"kind":"session","id":"\ud800","ownerValid":true,"visible":false,"order":1}
        ]"#;
        assert_eq!(
            review_edit(CURRENT, 3.0, requested, metadata).unwrap(),
            r#"{"status":"unowned","ref":{"kind":"session","id":"\ud800"}}"#
        );
        let visible = metadata.replace(r#""visible":false"#, r#""visible":true"#);
        let accepted = review_edit(CURRENT, 3.0, requested, &visible).unwrap();
        assert_eq!(
            accepted,
            r#"{"status":"accepted","layout":{"version":3,"groups":[],"ungrouped":[{"kind":"session","id":"\ud800"},{"kind":"session","id":"owned"}],"updatedAt":"request"}}"#
        );
    }

    #[test]
    fn creates_version_zero_and_refuses_to_advance_past_the_wire_limit() {
        let now = "now".encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            stage_layout_version(None, CURRENT, &now).unwrap(),
            r#"{"version":0,"groups":[],"ungrouped":[{"kind":"session","id":"owned"}],"updatedAt":"now"}"#
        );
        assert!(stage_layout_version(Some(MAX_LAYOUT_VERSION as f64), CURRENT, &now).is_err());
    }
}
