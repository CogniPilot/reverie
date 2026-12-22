use super::*;
use crate::plan_recovery_receipts::{self, Action};
use crate::worker_storage::instruction_temporary_name;
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

const COMPLETE: &str = r#"{"id":"move","employeeId":"casey","name":"Casey \ud800","oldSession":"old","newSession":"candidate","fromAccount":"first","toAccount":"second","phase":"completed","at":5,"sourceStopRequested":true,"sourceCleanupVerified":true,"recoveryAction":"adopt-existing","recoveredAt":6}"#;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn write(&self, wire: &str) {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(self.0.join(FILE))
            .unwrap()
            .write_all(wire.as_bytes())
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn keeps_the_adopted_move_held_until_its_exact_acknowledgement() {
    let fixture = Fixture::new();
    fixture.write(&format!("[{COMPLETE}]"));
    let office = InputOwner::acquire(&fixture.0).unwrap();
    let result = || {
        primary_owner(
            &fixture.0,
            &office,
            Some("move"),
            &Activity::default(),
            false,
        )
        .unwrap()
        .unwrap()
    };
    assert!(result().contains(r#""phase":"recovery-required""#));
    let file = fixture.0.join(FILE);
    let id: Vec<u16> = "move".encode_utf16().collect();
    plan_recovery_receipts::apply(&file, id.clone(), Action::Pending, None).unwrap();
    plan_recovery_receipts::apply(&file, id, Action::Confirm, Some(COMPLETE)).unwrap();
    let confirmed = result();
    assert!(confirmed.contains(r#""phase":"completed""#));
    assert!(confirmed.contains(r#"Casey \ud800"#));
    assert!(!confirmed.contains("recoveryAction"));
}

#[test]
fn startup_and_status_accept_the_same_exact_receipt_after_member_reordering() {
    let fixture = Fixture::new();
    let file = fixture.0.join(FILE);
    let office = InputOwner::acquire(&fixture.0).unwrap();
    let id: Vec<u16> = "move".encode_utf16().collect();
    plan_recovery_receipts::apply(&file, id.clone(), Action::Pending, None).unwrap();
    plan_recovery_receipts::apply(&file, id, Action::Confirm, Some(COMPLETE)).unwrap();
    let rest = COMPLETE
        .strip_prefix('{')
        .unwrap()
        .strip_suffix(r#","recoveredAt":6}"#)
        .unwrap();
    let reordered = format!(r#"[{{"recoveredAt":6,{rest}}}]"#);
    fixture.write(&reordered);
    let startup = crate::plan_move_journal::startup::load(&file).unwrap();
    assert_eq!(startup.wire, reordered);
    assert!(startup.changes.is_empty());
    assert!(
        primary_owner(
            &fixture.0,
            &office,
            Some("move"),
            &Activity::default(),
            false
        )
        .unwrap()
        .unwrap()
        .contains(r#""phase":"completed""#)
    );
    fixture.write(&reordered.replace(r#""toAccount":"second""#, r#""toAccount":"altered""#));
    assert!(crate::plan_move_journal::startup::load(&file).is_err());
    assert!(
        primary_owner(
            &fixture.0,
            &office,
            Some("move"),
            &Activity::default(),
            false
        )
        .is_err()
    );
}

#[test]
fn a_startup_snapshot_holds_unverified_completion_without_rewriting_original_rows() {
    let fixture = Fixture::new();
    let wire = format!(r#"[{COMPLETE},{{"id":"ordinary","phase":"checking"}}]"#);
    fixture.write(&wire);
    let file = fixture.0.join(FILE);
    let snapshot = crate::plan_move_journal::startup::load(&file).unwrap();
    assert_eq!(snapshot.wire, wire);
    assert_eq!(snapshot.changes.len(), 1);
    assert_eq!(snapshot.changes[0].index, 0);
    assert_eq!(snapshot.changes[0].phase, Phase::RecoveryRequired);
    assert_eq!(fs::read_to_string(file).unwrap(), wire);
}

#[test]
fn refuses_duplicate_move_keys_and_a_rebound_data_root() {
    let first = Fixture::new();
    let second = Fixture::new();
    let office = InputOwner::acquire(&first.0).unwrap();
    assert!(primary_owner(&second.0, &office, None, &Activity::default(), false).is_err());
    first.write(&format!("[{COMPLETE},{COMPLETE}]"));
    assert!(primary_owner(&first.0, &office, None, &Activity::default(), false).is_err());
}

#[test]
fn docker_completion_requires_the_published_destination_and_handoff() {
    use serde_json::json;

    let fixture = Fixture::new();
    let office = InputOwner::acquire(&fixture.0).unwrap();
    let mut record = json!({
        "id": "move", "employeeId": "casey", "name": "Casey", "phase": "completed", "at": 5,
        "oldSession": "old", "newSession": "new", "fromAccount": "first", "toAccount": "second",
        "requestDigest": "digest",
        "dockerReplacement": {
            "seed": {
                "moveId": "move", "requestDigest": "digest", "handoff": "private brief",
                "source": {"record": {"employeeId": "casey"}, "binding": {"sessionId": "old"}},
                "target": {"accountId": "second", "sessionId": "new"}
            },
            "sourceStop": {"phase": "closed"}, "work": {"phase": "ready"},
            "paidDispatch": {"phase": "issued"}, "companyPublication": {"phase": "published"},
            "handoff": {"phase": "submitted"}
        }
    });
    let stored = |record: &serde_json::Value| fixture.write(&json!([record]).to_string());
    let visible = || {
        primary_owner(
            &fixture.0,
            &office,
            Some("move"),
            &Activity::default(),
            false,
        )
    };
    stored(&record);
    let published = visible().unwrap().unwrap();
    assert!(published.contains(r#""phase":"completed""#));
    assert!(published.contains(r#""handoffState":"delivered""#));
    assert!(!published.contains("private brief"));

    record["dockerReplacement"]["handoff"]["phase"] = json!("issued");
    stored(&record);
    assert!(visible().is_err());
    record["phase"] = json!("checking");
    stored(&record);
    let held = visible().unwrap().unwrap();
    assert!(held.contains(r#""phase":"recovery-required""#));
    assert!(held.contains(r#""handoffState":"unconfirmed""#));
}
