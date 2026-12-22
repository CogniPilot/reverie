use super::*;
use crate::{plan_move_journal::status::encode, worker_storage::instruction_temporary_name};
use std::{
    cell::Cell,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
};

const FIXTURE: &str = include_str!("../capacity/tests/legacy-row.json");
const EPOCH: &str = "80000000-0000-4000-8000-000000000008";

fn row() -> Object {
    let Value::Object(row) = js_json::parse_unique(FIXTURE, 128).unwrap() else {
        unreachable!();
    };
    row
}

fn write_row(file: &std::path::Path, row: &Object) {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)
        .unwrap()
        .write_all(encode(&Value::Array(vec![Value::Object(row.clone())])).as_bytes())
        .unwrap();
}

#[test]
fn dispatch_rechecks_file_custody_epoch_and_reserve_even_after_a_valid_snapshot() {
    let directory = std::env::temp_dir().join(instruction_temporary_name().unwrap());
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let file = directory.join("plan-moves.json");
    let capacity = SettlementCapacity::default();
    let mut row = row();
    let bytes = capacity.budget_record(&row).unwrap().unwrap();
    row.set(BUDGET, budget(bytes));
    write_row(&file, &row);
    let original = continuation(FIXTURE).unwrap().original;
    let id: Vec<_> = original.id.encode_utf16().collect();
    let seed = original.seed_digest.unwrap();
    let mut actor = JournalActor::new(file.clone(), capacity);
    let checks = Cell::new(0);
    let validation = |_: &str| {
        checks.set(checks.get() + 1);
        Ok::<_, ()>(())
    };
    let fence = |actor: &mut JournalActor, epoch| {
        actor.require_current(
            Currency {
                id: &id,
                epoch,
                seed_digest: &seed,
                read_completed: false,
            },
            validation,
        )
    };

    fence(&mut actor, EPOCH).unwrap();
    fence(&mut actor, EPOCH).unwrap();
    assert_eq!(checks.get(), 1);
    assert!(matches!(
        fence(&mut actor, "old"),
        Err(CurrencyError::Refused(CHANGED))
    ));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        fence(&mut actor, EPOCH),
        Err(CurrencyError::Store(_))
    ));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();

    row.set(BUDGET, budget(bytes - 1));
    write_row(&file, &row);
    assert!(matches!(
        fence(&mut actor, EPOCH),
        Err(CurrencyError::Refused(RESERVE))
    ));
    assert_eq!(checks.get(), 2);

    row.set(BUDGET, budget(bytes));
    row.set("at", Value::Number(2.0));
    write_row(&file, &row);
    let raced = actor.require_current(
        Currency {
            id: &id,
            epoch: EPOCH,
            seed_digest: &seed,
            read_completed: false,
        },
        |_| {
            row.set("phase", Value::String("failed".encode_utf16().collect()));
            write_row(&file, &row);
            Ok::<_, ()>(())
        },
    );
    assert!(matches!(
        raced,
        Err(CurrencyError::Store(StoreError::Refused(
            StoreFault::Changed
        )))
    ));

    assert!(matches!(
        fence(&mut actor, EPOCH),
        Err(CurrencyError::Refused(TERMINAL))
    ));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn continuation_binds_the_original_scope_and_uses_durable_dispatch_evidence() {
    let before = continuation(FIXTURE).unwrap();
    assert!(!before.dispatch_issued);
    assert_eq!(before.phase, Phase::Waiting);
    let mut row = row();
    let cursor = object(row.get(CURSOR)).unwrap();
    let seed = encode(cursor.get("seed").unwrap());
    let settled = super::super::capacity::maximum_states(&seed, EPOCH).unwrap();
    let Value::Array(mut states) = js_json::parse_unique(&settled, 128).unwrap() else {
        unreachable!();
    };
    let settled = states.pop().unwrap();
    row.set(CURSOR, settled.clone());
    let saved = continuation(&encode(&Value::Object(row.clone()))).unwrap();
    assert!(saved.dispatch_issued);
    assert!(saved.original == before.original);

    let mut forged = row.clone();
    let mut cursor = object(Some(&settled)).unwrap().clone();
    cursor.set("paidDispatch", Value::Null);
    forged.set(CURSOR, Value::Object(cursor));
    assert!(continuation(&encode(&Value::Object(forged))).is_err());

    row.set("owner", Value::String(vec![0xd800]));
    assert!(continuation(&encode(&Value::Object(row))).is_err());
    assert!(
        continuation(&FIXTURE.replacen(
            r#""id": "synthetic-move""#,
            r#""id": "synthetic-move", "id": "other""#,
            1
        ))
        .is_err()
    );
}
