use super::*;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(crate::worker_storage::instruction_temporary_name().unwrap());
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn image(digit: u8) -> String {
    format!("sha256:{digit:064x}")
}

fn confirmed(digit: u8, at: u64) -> Change {
    Change::Confirm {
        entry: Confirmation {
            image_id: image(digit),
            client_manifest_digest: "b".repeat(64),
            tools_manifest_digest: "c".repeat(64),
            confirmed_at: at,
        },
    }
}

#[test]
fn merges_concurrent_history_and_keeps_refutations_against_stale_confirmations() {
    let fixture = Fixture::new();
    let (first, readable) = Store::open(fixture.0.clone());
    assert!(readable);
    let (second, _) = Store::open(fixture.0.clone());
    first.update(confirmed(1, 20)).unwrap();
    first.update(Change::Refute { image_id: image(2) }).unwrap();
    second.update(confirmed(2, 22)).unwrap();
    second.update(confirmed(3, 24)).unwrap();
    first
        .update(Change::Tell {
            key: Some("known-good|sha256:example|sha256:fallback".into()),
        })
        .unwrap();
    let saved = History::read(&fixture.0).unwrap();
    let good: Vec<_> = saved
        .confirmed()
        .iter()
        .map(|entry| entry.image_id.clone())
        .collect();
    assert_eq!(good, [image(3), image(1)]);
    assert!(saved.is_refuted(&image(2)));
    assert_eq!(saved, first.snapshot().unwrap());
}

#[test]
fn persists_the_existing_wire_and_refreshes_only_after_the_confirmation_interval() {
    let fixture = Fixture::new();
    let (store, _) = Store::open(fixture.0.clone());
    let file = fixture.0.join(FILE_NAME);
    store.update(confirmed(1, 20)).unwrap();
    let first = fs::read(&file).unwrap();
    store.update(confirmed(1, 19)).unwrap();
    store
        .update(confirmed(1, 20 + CONFIRM_AGAIN_MS - 1))
        .unwrap();
    assert_eq!(fs::read(&file).unwrap(), first);
    store.update(confirmed(1, 20 + CONFIRM_AGAIN_MS)).unwrap();
    assert_eq!(
        History::read(&fixture.0).unwrap().confirmed()[0].confirmed_at,
        20 + CONFIRM_AGAIN_MS
    );
    assert_eq!(
        fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn preserves_foreign_bytes_and_replays_pending_observations_under_custody() {
    let fixture = Fixture::new();
    let file = fixture.0.join(FILE_NAME);
    let foreign = fixture.0.join("foreign");
    fs::write(&foreign, b"untouched").unwrap();
    symlink(&foreign, &file).unwrap();
    let (store, readable) = Store::open(fixture.0.clone());
    assert!(!readable);
    assert!(store.update(Change::Refute { image_id: image(2) }).is_err());
    assert!(store.snapshot().unwrap().is_refuted(&image(2)));
    assert_eq!(fs::read(&foreign).unwrap(), b"untouched");
    fs::remove_file(&file).unwrap();
    fs::write(&file, b"legacy malformed").unwrap();
    assert!(History::observe(&fixture.0).unwrap().is_none());
    store.update(confirmed(1, 12)).unwrap();
    let saved = History::read(&fixture.0).unwrap();
    assert!(saved.is_refuted(&image(2)));
    assert_eq!(saved.confirmed()[0].image_id, image(1));
}

#[test]
fn a_retry_confirms_durability_even_if_the_previous_rename_took_effect() {
    use crate::faults::{Point, STATE, reset};

    let fixture = Fixture::new();
    let (store, _) = Store::open(fixture.0.clone());
    let refuse_sync = || {
        STATE.with(|state| {
            state.borrow_mut().hook = Some(Box::new(|point, _| {
                need(point != Point::DirectorySync, StoreFault::Io)
            }));
        });
    };
    refuse_sync();
    let written = store.update(confirmed(1, 12));
    reset();
    assert!(written.unwrap_err().is_uncertain());
    assert_eq!(
        History::read(&fixture.0).unwrap().confirmed()[0].image_id,
        image(1)
    );

    refuse_sync();
    let retry = store.update(confirmed(1, 12));
    reset();
    assert!(retry.is_err());
    store.update(confirmed(1, 12)).unwrap();
    assert!(store.state.lock().unwrap().pending.is_empty());
}

#[test]
fn bounds_confirmed_and_refuted_evidence_and_keeps_the_current_notice() {
    let fixture = Fixture::new();
    let (store, _) = Store::open(fixture.0.clone());
    for id in 1..=9 {
        store.update(confirmed(id, u64::from(id))).unwrap();
    }
    for id in 21..=40 {
        store
            .update(Change::Refute {
                image_id: image(id),
            })
            .unwrap();
    }
    store
        .update(Change::Tell {
            key: Some("held|installed|".into()),
        })
        .unwrap();
    let saved = History::read(&fixture.0).unwrap();
    assert_eq!(saved.confirmed().len(), GOOD_LIMIT);
    assert_eq!(saved.confirmed()[0].image_id, image(9));
    assert_eq!(saved.refuted.len(), REFUTED_LIMIT);
    assert!(saved.is_refuted(&image(40)));
    assert!(!saved.is_refuted(&image(21)));
    assert_eq!(saved.told.as_deref(), Some("held|installed|"));
    store.update(Change::Tell { key: None }).unwrap();
    assert!(
        !fs::read_to_string(fixture.0.join(FILE_NAME))
            .unwrap()
            .contains("\"told\"")
    );
}
