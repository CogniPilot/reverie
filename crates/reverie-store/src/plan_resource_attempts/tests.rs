use super::*;
use crate::worker_storage::instruction_temporary_name;
use std::{
    fs::{self, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    sync::Barrier,
    thread,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn ledger(&self) -> Ledger {
        Ledger::new(&self.0.join("moves.json")).unwrap()
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(self.0.join(name))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn id(seed: usize) -> String {
    format!("00000000-0000-4000-8000-{seed:012x}")
}

#[test]
fn claims_the_operation_once_across_independent_callers() {
    let fixture = Fixture::new();
    let barrier = Barrier::new(2);
    thread::scope(|scope| {
        let attempt = |number| {
            let ledger = fixture.ledger();
            barrier.wait();
            ledger.start(id(1), id(number), None, &[]).is_ok()
        };
        let first = scope.spawn(move || attempt(2));
        let second = scope.spawn(move || attempt(3));
        assert_ne!(first.join().unwrap(), second.join().unwrap());
    });
    assert_eq!(fixture.ledger().active(None).unwrap().len(), 1);
}

#[test]
fn loads_the_existing_wire_and_scopes_dispatch_and_observations() {
    let fixture = Fixture::new();
    let ledger = fixture.ledger();
    let wire = format!(
        r#"[{{"operationId":"{}","employeeId":"{}","owner":null,"phase":"preparing"}}]"#,
        id(1),
        id(2)
    );
    fixture.write(&ledger.active, wire.as_bytes());
    assert!(ledger.active(Some("other")).unwrap().is_empty());
    assert!(
        ledger
            .dispatch(&id(1), Some("other"), Phase::Dispatching)
            .is_err()
    );
    assert!(ledger.start(id(3), id(2), None, &[]).is_err());
    ledger.dispatch(&id(1), None, Phase::Dispatching).unwrap();
    assert!(ledger.dispatch(&id(1), None, Phase::NotStarted).is_err());
    assert!(ledger.start(id(1), id(2), None, &[id(1)]).is_err());
    let saved = fs::read_to_string(fixture.0.join(&ledger.active)).unwrap();
    assert_eq!(saved, wire.replace("preparing", "dispatching"));
    fs::set_permissions(
        fixture.0.join(&ledger.active),
        Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(ledger.active(None).is_err());
}

#[test]
fn resumes_interrupted_eviction_and_keeps_receipts_with_unknown_outcomes() {
    let fixture = Fixture::new();
    let ledger = fixture.ledger();
    let mut rows: Vec<_> = (0..ACTIVE_LIMIT)
        .map(|index| Entry {
            operation_id: id(index),
            employee_id: id(index + 1000),
            owner: Owner::Primary(()),
            phase: Phase::Dispatching,
        })
        .collect();
    rows[1].phase = Phase::NotStarted;
    fixture.write(&ledger.active, &encode(&rows).unwrap());
    fixture.write(&ledger.settled, &encode(&rows[1..2]).unwrap());
    ledger.start(id(500), id(501), None, &[]).unwrap();
    let active = ledger.active(None).unwrap();
    assert_eq!(active[0], rows[0]);
    assert_eq!(active.len(), ACTIVE_LIMIT);
    assert!(!active.iter().any(|row| row.operation_id == id(1)));
    assert_eq!(ledger.settled(&id(1), None).unwrap(), Some(rows[1].clone()));
    assert!(ledger.start(id(1), id(502), None, &[]).is_err());
}
