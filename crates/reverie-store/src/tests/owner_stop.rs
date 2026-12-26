use super::Tree;
use crate::StoreError;
use crate::faults::{self, Point};
use crate::owner_stop::{OwnerStop, OwnerStopJournal};
use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};

const SESSION: &str = "session-1";
const FIRST: &str = "0123456789abcdef0123456789abcdef";
const SECOND: &str = "ffffffffffffffffffffffffffffffff";

#[test]
fn owner_stop_existing_bytes_survive_and_fence_blocks_stale_writes() {
    let tree = Tree::new();
    let root = tree.root.join("owner-stops");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let record = root.join("session-1.json");
    let bytes = br#"{"fence":"0123456789abcdef0123456789abcdef","notAfter":-1.0,"other":null}"#;
    fs::write(&record, bytes).unwrap();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();

    let mut original = OwnerStopJournal::new(root.clone());
    let mut second = OwnerStopJournal::new(root);
    let stop = OwnerStop::new(FIRST.into(), -1.0).unwrap();
    assert_eq!(
        original.records().unwrap().get(SESSION),
        Some(&Some(stop.clone()))
    );
    assert!(original.pending(SESSION));
    assert!(original.settlement_current(SESSION, FIRST).unwrap());
    original.record(SESSION, &stop).unwrap();
    assert_eq!(fs::read(&record).unwrap(), bytes);

    let replacement = OwnerStop::new(SECOND.into(), 1.0).unwrap();
    assert!(second.record(SESSION, &replacement).is_err());
    assert!(second.clear(SESSION, FIRST).unwrap());
    second.record(SESSION, &replacement).unwrap();
    assert!(!original.settlement_current(SESSION, FIRST).unwrap());
    assert!(original.settlement_current(SESSION, SECOND).unwrap());
    assert!(!original.clear(SESSION, FIRST).unwrap());
    assert!(original.pending(SESSION));
    assert!(original.clear(SESSION, SECOND).unwrap());
    assert!(!second.pending(SESSION));
    assert!(!second.settlement_current(SESSION, SECOND).unwrap());
}

#[test]
fn owner_stop_corrupt_or_rebound_records_cannot_be_cleared_or_overwritten() {
    let tree = Tree::new();
    let root = tree.root.join("owner-stops");
    let mut store = OwnerStopJournal::new(root.clone());
    let record = root.join("session-1.json");
    let stop = OwnerStop::new(FIRST.into(), 1.0).unwrap();
    assert!(!store.pending(SESSION));
    store.record(SESSION, &stop).unwrap();

    fs::write(&record, b"invalid").unwrap();
    assert!(store.pending(SESSION));
    assert!(store.settlement_current(SESSION, FIRST).is_err());
    assert_eq!(store.records().unwrap().get(SESSION), Some(&None));
    assert!(!store.clear(SESSION, FIRST).unwrap());
    assert!(store.record(SESSION, &stop).is_err());

    fs::rename(&root, tree.root.join("renamed")).unwrap();
    symlink(tree.root.join("renamed"), &root).unwrap();
    assert!(store.pending("other-session"));
    assert!(store.settlement_current(SESSION, FIRST).is_err());
    assert!(store.records().is_err());
    assert!(store.clear(SESSION, FIRST).is_err());
    assert_eq!(fs::read(record).unwrap(), b"invalid");
}

#[test]
fn owner_stop_holds_after_unconfirmed_remove_until_same_fence_syncs() {
    let tree = Tree::new();
    let root = tree.root.join("owner-stops");
    let mut store = OwnerStopJournal::new(root.clone());
    let stop = OwnerStop::new(FIRST.into(), 1.0).unwrap();
    store.record(SESSION, &stop).unwrap();
    faults::STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            if point == Point::DirectorySync {
                Err(StoreError::io(io::Error::other("sync lost")))
            } else {
                Ok(())
            }
        }));
    });
    assert!(store.clear(SESSION, FIRST).unwrap_err().is_uncertain());
    assert!(!root.join("session-1.json").exists());
    assert!(store.pending(SESSION));
    assert!(store.settlement_current(SESSION, FIRST).unwrap());
    assert!(!store.settlement_current(SESSION, SECOND).unwrap());
    assert!(!store.pending("other-session"));

    faults::reset();
    assert!(!store.clear(SESSION, SECOND).unwrap());
    assert!(store.pending(SESSION));
    assert!(store.clear(SESSION, FIRST).unwrap());
    assert!(!store.pending(SESSION));
}

#[test]
fn owner_stop_unconfirmed_publication_reopens_as_held() {
    let tree = Tree::new();
    let root = tree.root.join("owner-stops");
    let store = OwnerStopJournal::new(root.clone());
    let stop = OwnerStop::new(FIRST.into(), 1.0).unwrap();
    faults::STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, path| {
            if point == Point::DirectorySync && path.ends_with("owner-stops") {
                Err(StoreError::io(io::Error::other("sync lost")))
            } else {
                Ok(())
            }
        }));
    });
    assert!(store.record(SESSION, &stop).unwrap_err().is_uncertain());
    faults::reset();

    let restarted = OwnerStopJournal::new(root);
    assert!(restarted.pending(SESSION));
    assert_eq!(
        restarted.records().unwrap().get(SESSION),
        Some(&Some(stop.clone()))
    );
    restarted.record(SESSION, &stop).unwrap();
    assert!(restarted.pending(SESSION));
}
