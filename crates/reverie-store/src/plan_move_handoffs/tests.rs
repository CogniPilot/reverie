use super::*;
use crate::worker_storage::instruction_temporary_name;
use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    sync::Barrier,
    thread,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join("handoffs.json")
    }

    fn store(&self) -> HandoffStore {
        HandoffStore::new(&self.file()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn candidate() -> Candidate {
    Candidate {
        move_id: "move-1".to_owned(),
        employee_id: "employee".to_owned(),
        session_id: "session".to_owned(),
        text: "resume\r\nwork".encode_utf16().collect(),
        typed: false,
        closed_at: 1240,
    }
}

#[test]
fn confirms_the_exact_issued_handoff_and_preserves_the_original_cutoff() {
    let fixture = Fixture::new();
    let store = fixture.store();
    assert_eq!(store.read(|| Some(1234)).unwrap().since, 1234);
    let candidate = candidate();
    let issued = store.claim(&candidate, 1245).unwrap();
    assert!(store.claim(&candidate, 1246).is_err());
    assert_eq!(
        store.read(|| None).unwrap().moves["move-1"].phase,
        Phase::Issued
    );
    issued.confirm(1247).unwrap();

    let reopened = fixture
        .store()
        .read(|| panic!("read must keep cutoff"))
        .unwrap();
    assert_eq!(reopened.since, 1234);
    let recorded = &reopened.moves["move-1"];
    assert_eq!(recorded.phase, Phase::Delivered);
    assert_eq!(recorded.at, 1247);
    assert_eq!(
        recorded.digest,
        submission_digest(&"resume work".encode_utf16().collect::<Vec<_>>())
    );
    assert_eq!(
        fs::metadata(fixture.file()).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn independently_opened_writers_cannot_issue_the_same_handoff_twice() {
    let fixture = Fixture::new();
    fixture.store().read(|| Some(1234)).unwrap();
    let stores = [fixture.store(), fixture.store()];
    let barrier = Barrier::new(stores.len());
    let issued = thread::scope(|scope| {
        let barrier = &barrier;
        stores
            .map(|store| {
                scope.spawn(move || {
                    barrier.wait();
                    store.claim(&candidate(), 1250).is_ok()
                })
            })
            .map(|worker| worker.join().unwrap())
    });
    assert_eq!(issued.into_iter().filter(|value| *value).count(), 1);
    let saved = fixture
        .store()
        .read(|| panic!("read must keep cutoff"))
        .unwrap();
    assert_eq!(saved.since, 1234);
    assert_eq!(saved.moves["move-1"].phase, Phase::Issued);
}

#[test]
fn missing_or_replaced_ledger_cannot_claim_or_confirm_the_original_input() {
    let fixture = Fixture::new();
    let original = candidate();
    let store = fixture.store();
    assert!(store.claim(&original, 1250).is_err());
    store.read(|| Some(1234)).unwrap();
    let issued = store.claim(&original, 1250).unwrap();
    store
        .update(|ledger| {
            ledger.moves.get_mut("move-1").unwrap().session_id = "another-session".into();
            Ok(())
        })
        .unwrap();
    assert!(issued.confirm(1260).is_err());
    assert_eq!(
        store.read(|| None).unwrap().moves["move-1"].phase,
        Phase::Issued
    );
    fs::remove_file(fixture.file()).unwrap();
    store.read(|| Some(1300)).unwrap();
    assert!(store.claim(&original, 1301).is_err());
}

#[test]
fn refuses_corrupt_or_rebound_storage_and_keeps_the_original_bytes() {
    let fixture = Fixture::new();
    let file = fixture.file();
    let original = br#"{"version":1,"purpose":"foreign"}"#;
    fs::write(&file, original).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let store = fixture.store();
    assert!(store.read(|| Some(1234)).is_err());
    assert!(store.claim(&candidate(), 1250).is_err());
    assert_eq!(fs::read(&file).unwrap(), original);

    let target = fixture.0.join("unchanged.json");
    fs::rename(&file, &target).unwrap();
    symlink(&target, &file).unwrap();
    assert!(store.read(|| Some(1234)).is_err());
    assert!(store.claim(&candidate(), 1250).is_err());
    assert_eq!(fs::read(target).unwrap(), original);
}
