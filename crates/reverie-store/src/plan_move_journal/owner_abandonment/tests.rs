use super::*;
use serde_json::json;
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(crate::worker_storage::instruction_temporary_name().unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn write(&self, wire: &str) {
        OpenOptions::new()
            .write(true)
            .create(true)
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

fn key() -> Key {
    Key {
        id: "move".into(),
        employee: "casey".into(),
        owner: None,
    }
}

fn row() -> serde_json::Value {
    json!({
        "id": "move",
        "employeeId": "casey",
        "name": "Casey",
        "oldSession": "before",
        "newSession": "after",
        "fromAccount": "source",
        "toAccount": "target",
        "phase": "starting",
        "at": 5,
        "requestDigest": "d".repeat(64),
        "dockerReplacement": {
            "version": 1,
            "purpose": "docker-plan-replacement-v1",
            "epoch": "11111111-1111-4111-8111-111111111111",
            "seed": {
                "moveId": "move",
                "requestDigest": "d".repeat(64),
                "source": {"record":{"employeeId":"casey"},"binding":{"sessionId":"before","containerId":"a".repeat(64)}},
                "target": {"sessionId":"after","accountId":"target"}
            }
        }
    })
}

#[test]
fn a_staged_closure_cannot_publish_over_a_held_target() {
    use crate::boxed_recovery::{Journal, OriginalProvider};
    use reverie_core::ids::{NativeOperationId, ProfileSessionId};

    let fixture = Fixture::new();
    let session = ProfileSessionId::parse("40000000-0000-4000-8000-000000000004").unwrap();
    let mut original = row();
    original["newSession"] = json!(session.as_str());
    original["dockerReplacement"]["seed"]["target"]["sessionId"] = json!(session.as_str());
    fixture.write(&json!([original]).to_string());
    let owner = InputOwner::acquire(&fixture.0).unwrap();
    let saved = load(&fixture.0, &owner, &key()).unwrap().unwrap();
    let staged = saved.prepare(&fixture.0, &owner, 123).unwrap();
    let original =
        OriginalProvider::new(NativeOperationId::from_random_bytes([4; 16]), None, [3; 32]);
    let attempt = owner
        .reserve_boxed_recovery(&session, &original, None)
        .unwrap();
    assert!(matches!(
        staged.publish(&fixture.0, &owner),
        Err(StoreError::Refused(StoreFault::Changed))
    ));
    saved.require_current(&fixture.0, &owner).unwrap();
    Journal::new(&fixture.0, &session)
        .abandon_unissued(&attempt)
        .unwrap();
    assert!(
        saved
            .prepare(&fixture.0, &owner, 124)
            .unwrap()
            .publish(&fixture.0, &owner)
            .unwrap()
            .confirm()
            .unwrap()
            .record()
            .owner_abandoned
    );
}

#[test]
fn closes_the_original_cold_move_using_the_shared_journal_and_keeps_other_rows() {
    let fixture = Fixture::new();
    let original = row();
    let peer = json!({"id":"peer","owner":"elsewhere","phase":"failed","private":"keep"});
    fixture.write(&json!([original.clone(), peer.clone()]).to_string());
    let office = InputOwner::acquire(&fixture.0).unwrap();
    let saved = load(&fixture.0, &office, &key()).unwrap().unwrap();
    assert_eq!(saved.record().phase, Phase::Starting);
    assert_eq!(
        saved.after_restart(&fixture.0).unwrap().phase,
        Phase::RecoveryRequired
    );
    assert!(saved.candidate().unwrap().is_none());
    let draft = saved.prepare(&fixture.0, &office, 123).unwrap();
    saved.require_current(&fixture.0, &office).unwrap();
    let closed = draft
        .publish(&fixture.0, &office)
        .unwrap()
        .confirm()
        .unwrap();
    let result: serde_json::Value =
        serde_json::from_str(&closed.public_result(&fixture.0).unwrap()).unwrap();
    assert_eq!(result["phase"], "failed");
    assert_eq!(result["dockerAbandonment"]["reason"], "owner-abandoned");
    assert_eq!(result["dockerAbandonment"]["at"], 123);
    assert!(result.get("dockerReplacement").is_none());
    assert!(result.get("requestDigest").is_none());
    let wire = fs::read_to_string(fixture.0.join(FILE)).unwrap();
    assert!(wire.starts_with(r#"[{"dockerAbandonment":{"version":1,"reason":"owner-abandoned","#));
    let persisted: serde_json::Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(
        persisted[0]["dockerReplacement"],
        original["dockerReplacement"]
    );
    assert_eq!(persisted[1], peer);
    drop(office);
    let restarted = InputOwner::acquire(&fixture.0).unwrap();
    assert!(
        load(&fixture.0, &restarted, &key())
            .unwrap()
            .unwrap()
            .record()
            .owner_abandoned
    );
}

#[test]
fn changed_row_scope_revocation_and_explicit_discard_leave_the_journal_unwritten() {
    let fixture = Fixture::new();
    fixture.write(&json!([row()]).to_string());
    let office = InputOwner::acquire(&fixture.0).unwrap();
    let base = load(&fixture.0, &office, &key()).unwrap().unwrap();
    let scoped = Key {
        owner: Some("other".into()),
        ..key()
    };
    assert!(load(&fixture.0, &office, &scoped).unwrap().is_none());
    let draft = base.prepare(&fixture.0, &office, 123).unwrap();
    drop(draft);
    let mut changed = row();
    changed["error"] = json!("a concurrent recovery observation");
    let wire = json!([changed]).to_string();
    fixture.write(&wire);
    assert!(base.require_current(&fixture.0, &office).is_err());
    assert!(base.prepare(&fixture.0, &office, 123).is_err());
    assert_eq!(fs::read_to_string(fixture.0.join(FILE)).unwrap(), wire);
}
