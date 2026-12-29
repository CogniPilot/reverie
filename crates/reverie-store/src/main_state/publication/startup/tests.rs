use super::*;
use std::path::Path;

const DEFAULTS: &str = r#"{"sessions":{},"config":{"mode":"default","pin":true},"tasks":{}}"#;
const SAVED: &str = r#"{"sessions":{"\ud800":{"id":"\ud800","legacy":true}},"config":{"extra":3,"mode":"custom"},"__proto__":{"keep":true}}"#;

fn file(text: &str) -> InitialFile {
    InitialFile::Present(Arc::from(text.as_bytes()))
}

fn open(main: InitialFile, backup: InitialFile) -> (MainStatePublication, MainStateImport) {
    let mut store = MainStatePublication::new("state.json".into());
    let startup = StateStartup::read(DEFAULTS, main, || backup).unwrap();
    let import = store.initialize(startup).unwrap();
    (store, import)
}

#[test]
fn healthy_primary_never_requests_backup_and_projects_only_metadata() {
    let startup =
        StateStartup::read(DEFAULTS, file(SAVED), || panic!("unexpected backup")).unwrap();
    let mut owner = MainStatePublication::new("state.json".into());
    let import = owner.initialize(startup).unwrap();
    assert_eq!(import.origin, StateOrigin::Main);
    assert!(owner.matches_observed(Some(SAVED.as_bytes())));
    assert_eq!(
        import.sessions.get(&[0xd800]),
        Some(r#"{"id":"\ud800","legacy":true}"#)
    );
    assert_eq!(
        import.metadata.json(),
        r#"{"config":{"extra":3,"mode":"custom","pin":true},"tasks":{},"__proto__":{"keep":true}}"#
    );
}

#[test]
fn absence_requires_both_reads_and_a_failed_observation_cannot_authorize_replacement() {
    let (empty, row) = open(InitialFile::Missing, InitialFile::Missing);
    assert_eq!(row.origin, StateOrigin::New);
    assert!(empty.matches_observed(None));
    for (primary, backup) in [
        (InitialFile::Missing, file("{")),
        (InitialFile::Unavailable, InitialFile::Missing),
        (file("{"), file("{")),
        (file("{}{"), InitialFile::Unavailable),
        (file(r#"{"sessions":[]}"#), InitialFile::Missing),
    ] {
        let (owner, row) = open(primary, backup);
        assert_eq!(row.origin, StateOrigin::Held);
        assert!(owner.prepare_write(Path::new("state.json")).is_err());
    }
}

#[test]
fn a_backup_can_supply_a_view_but_never_overwrite_an_ambiguous_primary() {
    for primary in [
        InitialFile::Unavailable,
        file(r#"{"sessions":{},"sess\u0069ons":{}}"#),
        file(r#"{"sessions":1}"#),
        InitialFile::Present(Arc::from(&b"\xff"[..])),
    ] {
        let (owner, row) = open(primary, file(SAVED));
        assert_eq!(row.origin, StateOrigin::HeldBackup);
        assert!(row.sessions.get(&[0xd800]).is_some());
        assert!(owner.prepare_write(Path::new("state.json")).is_err());
    }
}

#[test]
fn null_tasks_from_a_legacy_file_open_as_an_empty_table() {
    let (_, row) = open(file(r#"{"tasks":null}"#), InitialFile::Missing);
    assert_eq!(row.origin, StateOrigin::Main);
    let metadata: serde_json::Value = serde_json::from_str(&row.metadata.json()).unwrap();
    assert_eq!(metadata["tasks"], serde_json::json!({}));
}

#[test]
fn recovery_keeps_both_revisions_until_the_first_acknowledgement() {
    let (mut owner, row) = open(file("{"), file(SAVED));
    assert_eq!(row.origin, StateOrigin::Backup);
    assert!(owner.matches_observed(Some(b"{")));
    let path = Path::new("state.json");
    let queued = owner.prepare_write(path).unwrap();
    owner.record_acknowledged("{}".into());
    assert!(owner.prepare_write(path).unwrap().backup.is_none());
    assert_eq!(queued.backup.as_deref(), Some(SAVED.as_bytes()));
    assert!(owner.matches_observed(Some(b"{}")));
}

#[test]
fn explicit_recovery_retains_only_the_current_jobs_run_evidence_and_fences_all_jobs() {
    let backup = br#"{"cronJobs":{"old":{"id":"old","watchGeneration":"stale"},"live":{"id":"live","cursor":1}}}"#;
    let live = r#"{"cronJobs":{"live":{"id":"live","cursor":2,"watchGeneration":"current","enabled":true}},"cronJobRuns":{"r":{"id":"r","cronJobId":"live"},"orphan":{"id":"orphan","cronJobId":"old"}}}"#;
    let live = ApplicationFields::from_import(object(live).unwrap());
    let data = MainStateImport::from_backup(DEFAULTS, backup, &live).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&data.metadata.json()).unwrap();
    assert_eq!(saved["cronJobs"]["live"]["cursor"], 2);
    assert_eq!(saved["cronJobRuns"]["r"]["id"], "r");
    assert!(saved["cronJobRuns"].get("orphan").is_none());
    for key in ["old", "live"] {
        let job = &saved["cronJobs"][key];
        assert_eq!(job["enabled"], false);
        assert_eq!(job["recoveryUncertain"], true);
        assert!(job.get("watchGeneration").is_none());
        assert!(job["nextRunAt"].is_null());
    }
    assert!(MainStateImport::from_backup(DEFAULTS, br#"{"sessions":"bad"}"#, &live).is_err());
}
