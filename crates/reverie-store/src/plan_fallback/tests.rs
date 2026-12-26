use super::*;
use crate::worker_storage::instruction_temporary_name;
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
};

const INSTALLED: &str = r#"{"version":1,"purpose":"plan-fallback-v1","placements":{"ada":{"originalAccountId":"original","originalLabel":"A","movedTo":"backup","movedToLabel":"B","movedAt":23}},"marks":{"original":{"kind":"signed-out","reason":"","since":19,"lastAt":22,"strikes":1,"clearedAt":23}},"failed":{"ada":{"other":15}},"lastMoveAt":{"ada":23},"notices":{"original":{"since":19,"at":22}},"extraUsage":{"backup\ud83d":25},"inFlight":{"moveId":"m2","employeeId":"ada","kind":"back","actor":"office supervisor","fromAccount":"backup","fromLabel":"B","toAccount":"original","toLabel":"A","originalAccountId":"original","originalLabel":"A","reason":"restored","at":26}}"#;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn store(&self) -> PlanFallbackStore {
        PlanFallbackStore::new(self.0.clone())
    }

    fn seed(&self, raw: &[u8]) {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.0.join(FILE_NAME))
            .unwrap()
            .write_all(raw)
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn existing_in_flight_move_and_billing_snapshot_reopen_without_schema_changes() {
    let fixture = Fixture::new();
    fixture.seed(INSTALLED.as_bytes());
    let store = fixture.store();
    let saved = store.load().unwrap();
    let account: Vec<u16> = "backup".encode_utf16().chain([0xd83d]).collect();
    assert_eq!(saved.extra_usage_at(&account), Some(25.0));

    let updated = saved.state_json().replace("\":25}", "\":26}");
    store.save(&updated).unwrap();
    assert_eq!(fixture.store().load().unwrap().state_json(), updated);
    let file = fixture.0.join(FILE_NAME);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        INSTALLED.replace("\":25}", "\":26}")
    );
    assert_eq!(
        fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn two_handles_cannot_replace_a_newer_in_flight_snapshot() {
    let fixture = Fixture::new();
    let one = fixture.store();
    let two = fixture.store();
    let empty = one.load().unwrap().state_json();
    assert_eq!(two.load().unwrap().state_json(), empty);
    let document = State::decode_document(INSTALLED.as_bytes())
        .unwrap()
        .state_json();
    one.save(&document).unwrap();
    assert!(one.readable());
    assert!(!two.readable());
    assert_eq!(
        two.save(&empty).unwrap_err().code(),
        StoreFault::Changed.code()
    );
    assert!(!two.readable());
    assert_eq!(two.load().unwrap().state_json(), document);
    two.save(&empty).unwrap();
    assert_eq!(one.load().unwrap().state_json(), empty);
}

#[test]
fn a_publication_with_unconfirmed_durability_can_be_confirmed() {
    use crate::faults::{Point, STATE, reset};

    let fixture = Fixture::new();
    let store = fixture.store();
    let document = State::decode_document(INSTALLED.as_bytes())
        .unwrap()
        .state_json();
    store.load().unwrap();
    STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            need(point != Point::DirectorySync, StoreFault::Io)
        }));
    });
    let first_save = store.save(&document);
    reset();
    assert!(first_save.unwrap_err().is_uncertain());
    assert!(!store.readable());
    assert_eq!(
        fs::read(fixture.0.join(FILE_NAME)).unwrap(),
        INSTALLED.as_bytes()
    );

    store.save(&document).unwrap();
    assert!(store.readable());
    assert_eq!(fixture.store().load().unwrap().state_json(), document);
}

#[test]
fn unrecognized_document_is_held_and_preserved() {
    let fixture = Fixture::new();
    let raw = br#"{"version":2,"purpose":"plan-fallback-v1","inFlight":{"moveId":"m2"}}"#;
    fixture.seed(raw);
    let store = fixture.store();
    assert!(store.load().is_err());
    assert!(!store.readable());
    assert!(store.save(&State::default().state_json()).is_err());
    assert_eq!(fs::read(fixture.0.join(FILE_NAME)).unwrap(), raw);
}

#[test]
fn a_billing_observation_keeps_the_original_move_and_requires_current_authority() {
    let fixture = Fixture::new();
    fixture.seed(INSTALLED.as_bytes());
    let writer = fixture.store();
    let account: Vec<_> = "observed".encode_utf16().collect();
    let file = fixture.0.join(FILE_NAME);

    assert!(
        writer
            .record_extra_usage(account.clone(), 100.0, || false)
            .is_err()
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), INSTALLED);

    assert!(
        writer
            .record_extra_usage(account.clone(), 100.0, || true)
            .unwrap()
    );
    let expected = INSTALLED.replace(
        r#""extraUsage":{"backup\ud83d":25}"#,
        r#""extraUsage":{"backup\ud83d":25,"observed":100}"#,
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);
    assert!(
        !writer
            .record_extra_usage(account.clone(), 3_600_099.0, || panic!(
                "coalesced observation"
            ))
            .unwrap()
    );
    assert!(
        writer
            .record_extra_usage(account, 3_600_100.0, || true)
            .unwrap()
    );
}
