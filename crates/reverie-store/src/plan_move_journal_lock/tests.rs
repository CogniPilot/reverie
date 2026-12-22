use super::*;
use crate::worker_storage::instruction_temporary_name;
use reverie_core::plan_move::activity::Activity;
use serde_json::json;
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};

struct JournalDirectory(PathBuf);

impl JournalDirectory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}

fn seeded_journal(fixture: &JournalDirectory, wire: &str) -> PlanMoveJournalLock {
    let mut lock = PlanMoveJournalLock::open(&fixture.0.join("moves.json")).unwrap();
    assert!(lock.try_acquire().unwrap());
    let revision = lock.read().unwrap().load().unwrap();
    let draft = revision.write(wire.to_owned()).prepare().unwrap();
    draft.publish(&lock).unwrap().confirm().unwrap();
    lock
}

#[test]
fn native_reservation_stages_exact_budgets_without_renaming_a_stale_draft() {
    use crate::plan_move_journal::capacity::SettlementCapacity;

    let fixture = JournalDirectory::new();
    let path = fixture.0.join("moves.json");
    let lock = seeded_journal(&fixture, "[]");
    let candidate = include_str!("../plan_move_journal/capacity/tests/legacy-row.json");
    let capacity = SettlementCapacity::default();
    let stage = || {
        let revision = lock.read().unwrap().load().unwrap();
        revision
            .reserve_docker(candidate, capacity.clone())
            .unwrap()
            .stage()
            .unwrap()
            .unwrap()
    };
    let stale = stage();
    assert_eq!(fs::read_to_string(&path).unwrap(), "[]");
    let newest = r#"[{"id":"newer","employeeId":"another","phase":"completed"}]"#;
    fs::write(&path, newest).unwrap();
    assert!(stale.publish(&lock).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), newest);

    let draft = stage();
    let row = draft.reserved_row().unwrap().to_owned();
    assert!(row.contains(&capacity.budget_wire(candidate).unwrap().unwrap()));
    draft.publish(&lock).unwrap().confirm().unwrap();
    lock.close().unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        format!("{},{}]", &newest[..newest.len() - 1], row)
    );
}

#[test]
fn retention_keeps_recovery_and_busy_rows_and_retries_a_failed_publication() {
    use crate::faults::{Point, STATE, reset};

    let fixture = JournalDirectory::new();
    let mut rows = vec![
        json!({"id":"archive","employeeId":"employee","phase":"completed","at":1}),
        json!({"id":"busy","employeeId":"employee","phase":"completed","at":2}),
        json!({"id":"owed","employeeId":"employee","phase":"failed","at":3,
            "dockerReplacement":{"companyPublication":{"phase":"issued"}}}),
        json!({"id":"latest","employeeId":"employee","phase":"completed","at":4}),
    ];
    rows.extend((0..78).map(|n| json!({
        "id":format!("filler-{n}"), "employeeId":format!("employee-{n}"), "phase":"completed", "at":5
    })));
    let observations = || {
        rows.iter()
            .map(|row| RetentionObservation {
                id: row["id"].as_str().unwrap().encode_utf16().collect(),
                phase: row["phase"].as_str().unwrap().parse().unwrap(),
            })
            .collect()
    };
    let wire = serde_json::to_string(&rows).unwrap();
    let lock = seeded_journal(&fixture, &wire);
    let activity = Activity::default();
    let _busy = activity
        .reserve("busy".into(), "employee".into(), false)
        .unwrap();
    STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            crate::error::need(point != Point::BeforeRename, StoreFault::Io)
        }));
    });
    let result = lock
        .retention(activity.clone(), observations())
        .unwrap()
        .run();
    reset();
    assert!(result.is_err());
    assert_eq!(
        fs::read_to_string(fixture.0.join("moves.json")).unwrap(),
        wire
    );
    let history = fixture.0.join("moves.json.history.jsonl");
    assert_eq!(fs::read_to_string(&history).unwrap().lines().count(), 1);
    let archived = lock
        .retention(activity.clone(), observations())
        .unwrap()
        .run()
        .unwrap();
    assert_eq!(archived, vec!["archive".encode_utf16().collect::<Vec<_>>()]);
    assert!(!activity.busy("archive"));
    let disk: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.0.join("moves.json")).unwrap()).unwrap();
    assert_eq!(disk.as_array().unwrap(), &rows[1..]);
    assert_eq!(fs::read_to_string(history).unwrap().lines().count(), 2);
    lock.close().unwrap();
}

#[test]
fn journal_history_preserves_exact_tokens_and_refuses_outstanding_recovery() {
    let fixture = JournalDirectory::new();
    let wire = r#"[{"id":"one\ud800","phase":"completed"},{"id":"two","phase":"failed","dockerReplacement":{"companyPublication":{"phase":"issued"}}}]"#;
    let lock = seeded_journal(&fixture, wire);
    let revision = lock.read().unwrap().load().unwrap();
    let history = fixture.0.join("moves.json.history.jsonl");
    let first = vec![111, 110, 101, 0xd800];
    let second = "two".encode_utf16().collect();
    let both = revision
        .archive(&lock, vec![first.clone(), second])
        .unwrap();
    assert_eq!(
        both.append().unwrap_err().code(),
        StoreFault::UnsettledPlanMove.code()
    );
    assert!(!history.exists());
    let selected = revision.archive(&lock, vec![first.clone()]).unwrap();
    assert_eq!(selected.append().unwrap(), vec![first]);
    assert_eq!(
        fs::read_to_string(history).unwrap(),
        "{\"id\":\"one\\ud800\",\"phase\":\"completed\"}\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("moves.json")).unwrap(),
        wire
    );
    lock.close().unwrap();
}

#[test]
fn a_failed_history_sync_retains_live_rows_and_can_be_confirmed_on_a_later_append() {
    use crate::faults::{Point, STATE, reset};

    let fixture = JournalDirectory::new();
    let wire = r#"[{"id":"one","phase":"completed"}]"#;
    let lock = seeded_journal(&fixture, wire);
    let revision = lock.read().unwrap().load().unwrap();
    let archive = || {
        revision
            .archive(&lock, vec!["one".encode_utf16().collect()])
            .unwrap()
    };
    STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            crate::error::need(point != Point::DirectorySync, StoreFault::Io)
        }))
    });
    let first = archive().append();
    let second = archive().append();
    reset();
    assert!(first.is_err() && second.is_err());
    assert_eq!(
        fs::read_to_string(fixture.0.join("moves.json")).unwrap(),
        wire
    );
    assert_eq!(
        archive().append().unwrap(),
        vec!["one".encode_utf16().collect::<Vec<_>>()]
    );
    lock.close().unwrap();
}

impl Drop for JournalDirectory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn shares_the_existing_lock_and_refuses_a_rebound_name() {
    let fixture = JournalDirectory::new();
    let directory = Directory::open_owner_writable(&fixture.0).unwrap();
    let journal = fixture.0.join("plan-moves.json");
    let lock = "plan-moves.json.lock";
    let first = directory.lock_named(lock).unwrap();

    let mut holder = PlanMoveJournalLock::open(&journal).unwrap();
    assert!(!holder.try_acquire().unwrap());
    close(first, CloseRole::Lock, &fixture.0).unwrap();
    assert!(holder.try_acquire().unwrap());
    holder.check().unwrap();

    fs::rename(fixture.0.join(lock), fixture.0.join("retired-lock")).unwrap();
    let replacement = directory.lock_named(lock).unwrap();
    assert_eq!(
        holder.check().unwrap_err().code(),
        StoreFault::LockRebound.code()
    );
    assert_eq!(
        holder.close().unwrap_err().code(),
        StoreFault::LockRebound.code()
    );
    let mut successor = PlanMoveJournalLock::open(&journal).unwrap();
    assert!(!successor.try_acquire().unwrap());
    close(replacement, CloseRole::Lock, &fixture.0).unwrap();
    assert!(successor.try_acquire().unwrap());
    successor.close().unwrap();
}

#[test]
fn a_plan_move_company_draft_shares_the_company_lock_and_rejects_a_stale_revision() {
    use crate::company_file::COMPANY;

    let fixture = JournalDirectory::new();
    let path = fixture.0.join(COMPANY.name);
    let before = r#"{"employees":[],"future":"preserved"}"#;
    fs::write(&path, before).unwrap();
    let directory = Directory::open_owner_writable(&fixture.0).unwrap();
    let first = directory.lock_named(COMPANY.lock).unwrap();
    let mut holder = PlanMoveJournalLock::open(&path).unwrap();
    assert!(!holder.try_acquire().unwrap());
    close(first, CloseRole::Lock, &fixture.0).unwrap();
    assert!(holder.try_acquire().unwrap());
    let observed = holder.read_company().unwrap().load().unwrap();
    assert_eq!(observed.wire(), Some(before));
    let stale = observed
        .write(r#"{"employees":[1]}"#.into())
        .prepare()
        .unwrap();
    let newer = r#"{"employees":[2],"future":"preserved"}"#;
    fs::write(&path, newer).unwrap();
    assert!(matches!(stale.publish(&holder), Err(error) if !error.is_uncertain()));
    assert_eq!(fs::read_to_string(&path).unwrap(), newer);
    holder.close().unwrap();
    directory.close().unwrap();
}

#[test]
fn a_company_move_preserves_the_committed_revision_when_durability_is_unconfirmed() {
    use crate::{
        company_file::COMPANY,
        faults::{Point, STATE, reset},
    };

    let fixture = JournalDirectory::new();
    let path = fixture.0.join(COMPANY.name);
    fs::write(&path, r#"{"employees":[]}"#).unwrap();
    let mut holder = PlanMoveJournalLock::open(&path).unwrap();
    assert!(holder.try_acquire().unwrap());
    let observed = holder.read_company().unwrap().load().unwrap();
    let moved = r#"{"employees":[{"id":"synthetic","sessionId":"successor"}]}"#;
    let publication = observed
        .write(moved.into())
        .prepare()
        .unwrap()
        .publish(&holder)
        .unwrap();
    STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            crate::error::need(point != Point::DirectorySync, StoreFault::Io)
        }));
    });
    let uncertain = publication.confirm();
    reset();
    assert!(uncertain.unwrap_err().is_uncertain());
    assert_eq!(
        holder.read_company().unwrap().load().unwrap().wire(),
        Some(moved)
    );
    holder.close().unwrap();
}

#[test]
fn a_lost_lock_close_result_is_reported_after_consuming_the_descriptor_once() {
    use crate::faults::{STATE, reset};

    let fixture = JournalDirectory::new();
    let path = fixture.0.join("moves.json");
    let mut lock = PlanMoveJournalLock::open(&path).unwrap();
    assert!(lock.try_acquire().unwrap());
    STATE.with(|state| state.borrow_mut().close = Some(CloseRole::Lock));
    let outcome = lock.close();
    reset();
    assert!(matches!(outcome, Err(StoreError::CloseUnconfirmed { .. })));
    let mut successor = PlanMoveJournalLock::open(&path).unwrap();
    assert!(successor.try_acquire().unwrap());
    successor.close().unwrap();
}

#[test]
fn staged_publication_keeps_newer_bytes_when_a_writer_ignored_the_lock() {
    use std::os::unix::fs::OpenOptionsExt;

    let fixture = JournalDirectory::new();
    let path = fixture.0.join("moves.json");
    let mut lock = PlanMoveJournalLock::open(&path).unwrap();
    assert!(lock.try_acquire().unwrap());
    let revision = lock.read().unwrap().load().unwrap();
    let draft = revision.write("[1]".into()).prepare().unwrap();
    let mut external = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(&mut external, b"[2]").unwrap();
    let failure = draft.publish(&lock).err().unwrap();
    assert_eq!(failure.code(), StoreFault::Changed.code());
    assert!(!failure.is_uncertain());
    assert_eq!(fs::read_to_string(&path).unwrap(), "[2]");
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 2);
    lock.close().unwrap();
}

#[test]
fn native_edit_stays_bound_to_its_original_revision_through_publication() {
    use crate::plan_move_journal::capacity::SettlementCapacity;
    use reverie_contracts::js_json::{self, Value};

    let fixture = JournalDirectory::new();
    let seed = include_str!("../plan_move_journal/capacity/tests/legacy-row.json");
    let Value::Object(row) = js_json::parse_unique(seed, 128).unwrap() else {
        unreachable!();
    };
    let mut cursor = String::new();
    js_json::stringify(row.get("dockerReplacement").unwrap(), &mut cursor);
    let peer = r#"{"id":"other","note":"\ud800"}"#;
    let wire = format!("[{},{}]", seed.trim(), peer);
    let lock = seeded_journal(&fixture, &wire);
    let revision = lock.read().unwrap().load().unwrap();
    let id: Vec<_> = "synthetic-move".encode_utf16().collect();
    let capacity = SettlementCapacity::default();
    let draft = |epoch: &str| {
        let action = format!(r#"{{"kind":"claim","epoch":"{epoch}"}}"#);
        let draft = revision
            .edit_docker(&id, &cursor, &action)
            .unwrap()
            .stage(&capacity)
            .unwrap()
            .unwrap();
        assert!(draft.wire().contains(peer));
        let selected = draft.reserved_row().unwrap();
        let Value::Object(row) = js_json::parse_unique(selected, 128).unwrap() else {
            unreachable!();
        };
        assert!(row.get("dockerSettlementBudget").is_some());
        assert!(draft.wire().starts_with(&format!("[{selected},")));
        assert_eq!(
            fs::read_to_string(fixture.0.join("moves.json")).unwrap(),
            wire
        );
        draft
    };
    let stale = draft("00000000-0000-4000-8000-000000000002");
    draft("00000000-0000-4000-8000-000000000003")
        .publish(&lock)
        .unwrap()
        .confirm()
        .unwrap();
    assert_eq!(
        stale.publish(&lock).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    let current = lock.read().unwrap().load().unwrap();
    assert!(
        current
            .wire()
            .unwrap()
            .contains("00000000-0000-4000-8000-000000000003")
    );
    assert!(
        current
            .edit_docker(
                &id,
                &cursor,
                r#"{"kind":"phase","status":{"phase":"starting"}}"#
            )
            .is_err()
    );
    lock.close().unwrap();
}

#[test]
fn durability_worker_retains_the_lock_and_preserves_uncertain_publications() {
    use crate::faults::{Point, STATE, reset};

    let fixture = JournalDirectory::new();
    let path = fixture.0.join("moves.json");
    let mut lock = PlanMoveJournalLock::open(&path).unwrap();
    assert!(lock.try_acquire().unwrap());
    let revision = lock.read().unwrap().load().unwrap();
    let draft = revision.write("[1]".into()).prepare().unwrap();
    let published = draft.publish(&lock).unwrap();
    lock.close().unwrap();

    let mut successor = PlanMoveJournalLock::open(&path).unwrap();
    assert!(!successor.try_acquire().unwrap());
    STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            crate::error::need(point != Point::DirectorySync, StoreFault::Io)
        }))
    });
    let result = published.confirm();
    reset();
    assert!(result.unwrap_err().is_uncertain());
    assert!(successor.try_acquire().unwrap());
    let actual = successor.read().unwrap().load().unwrap();
    assert_eq!(actual.wire(), Some("[1]"));
    successor.close().unwrap();
}
