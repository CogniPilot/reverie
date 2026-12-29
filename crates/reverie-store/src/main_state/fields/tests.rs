use super::*;
use ApplicationKey::{Config, Jobs, Runs};

fn apply(fields: &mut ApplicationFields, key: ApplicationKey, json: &str) {
    let edit = fields.select(key, None).unwrap();
    fields.patch(edit, Some(json)).unwrap();
}

#[test]
fn only_supported_keys_and_rows_can_be_selected() {
    for key in [
        "tasks",
        "ralphLoop",
        "sessions",
        "extension",
        "__proto__",
        "",
    ] {
        assert!(ApplicationKey::parse(key).is_none());
    }
    let mut fields = ApplicationFields::default();
    apply(&mut fields, Config, r#"{"n":1}"#);
    let id = vec![110];
    assert!(fields.select(Config, Some(id.clone())).is_none());
    assert!(fields.read(Config, Some(&id)).is_none());
    let edit = fields.select(Config, None).unwrap();
    assert!(fields.patch(edit, None).is_err());
    assert_eq!(fields.json(), r#"{"config":{"n":1}}"#);
}

#[test]
fn malformed_or_ambiguous_replacements_leave_the_previous_revision_intact() {
    let mut fields = ApplicationFields::default();
    apply(&mut fields, Jobs, "{}");
    let good = fields.select(Jobs, Some(vec![0xd800])).unwrap();
    for input in [r#"{"o":{"a":0,"\u0061":3}}"#, "[]", "null", "true", "{}{}"] {
        let edit = fields.select(Jobs, Some(vec![0xd800])).unwrap();
        assert!(fields.patch(edit, Some(input)).is_err());
        assert_eq!(fields.json(), r#"{"cronJobs":{}}"#);
    }
    fields.patch(good, Some(r#"{"id":"\ud800"}"#)).unwrap();
    assert_eq!(fields.json(), r#"{"cronJobs":{"\ud800":{"id":"\ud800"}}}"#);
    let edit = fields.select(Jobs, Some(vec![0xd800])).unwrap();
    fields.patch(edit, None).unwrap();
    assert_eq!(fields.json(), r#"{"cronJobs":{}}"#);
}

#[test]
fn a_patch_must_still_fit_the_import_depth_after_assembly() {
    let mut fields = ApplicationFields::default();
    let nested = |depth| format!("{}0{}", r#"{"a":"#.repeat(depth), "}".repeat(depth));
    let deepest_field = nested(crate::main_state::MAX_DEPTH - 1);
    apply(&mut fields, Config, &deepest_field);
    let row = fields.select(Jobs, Some(vec![49])).unwrap();
    assert!(fields.patch(row, Some(&deepest_field)).is_err());
    let row = fields.select(Jobs, Some(vec![49])).unwrap();
    let deepest_row = nested(crate::main_state::MAX_DEPTH - 2);
    fields.patch(row, Some(&deepest_row)).unwrap();
    assert!(crate::main_state::publication::decode(fields.json().as_bytes()).is_ok());
}

#[test]
fn absent_keys_and_identical_replacements_still_have_distinct_revisions() {
    let mut fields = ApplicationFields::default();
    let prior = ApplicationFields::default();
    let foreign = prior.select(Runs, None).unwrap();
    assert!(fields.patch(foreign, Some("{}")).is_err());
    assert!(fields.seal(prior.checkpoint(FieldGroup::Watcher)).is_none());
    apply(&mut fields, Jobs, "{}");
    let stale = fields.select(Jobs, None).unwrap();
    let independent = fields.select(Runs, None).unwrap();
    apply(&mut fields, Jobs, "{}");
    assert!(fields.patch(stale, Some(r#"{"stale":true}"#)).is_err());
    fields.patch(independent, Some("{}")).unwrap();
    assert_eq!(fields.json(), r#"{"cronJobs":{},"cronJobRuns":{}}"#);
}

#[test]
fn later_changes_to_either_table_prevent_the_entire_rollback() {
    for changed in [Runs, Jobs] {
        let mut fields = ApplicationFields::default();
        let saved = fields.checkpoint(FieldGroup::Watcher);
        apply(&mut fields, Jobs, "{}");
        apply(&mut fields, Runs, "{}");
        let rollback = fields.seal(saved).unwrap();
        apply(&mut fields, changed, r#"{"next":{}}"#);
        let current = fields.json();
        assert!(!fields.rollback(rollback));
        assert_eq!(fields.json(), current);
    }
}

#[test]
fn rollback_restores_only_selected_values_without_restoring_stale_revisions() {
    let mut fields = ApplicationFields::default();
    apply(&mut fields, Jobs, r#"{"__proto__":{}}"#);
    let old = fields.select(Jobs, None).unwrap();
    let saved = fields.checkpoint(FieldGroup::Watcher);
    let row = fields
        .select(Jobs, Some("__proto__".encode_utf16().collect()))
        .unwrap();
    fields.patch(row, None).unwrap();
    apply(&mut fields, Runs, "{}");
    let rollback = fields.seal(saved).unwrap();
    let intermediate = fields.select(Runs, None).unwrap();
    apply(&mut fields, Config, r#"{"n":2}"#);
    assert!(fields.rollback(rollback));
    assert!(fields.patch(old, Some("{}")).is_err());
    assert!(fields.patch(intermediate, Some("{}")).is_err());
    assert_eq!(
        fields.json(),
        r#"{"cronJobs":{"__proto__":{}},"config":{"n":2}}"#
    );
}
