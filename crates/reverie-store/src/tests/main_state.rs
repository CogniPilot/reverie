mod disk;
mod submission;

use super::{Point, Tree, faults, fs, inject};
use crate::StoreError;
use crate::main_state::{SaveKind, publish};
use crate::private_fs::{CloseRole, Directory};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

const ORIGINAL: &[u8] = br#"{"unknownField":{"text":"\ud800"},"sessions":{}}"#;
const NEXT: &[u8] = br#"{"sessions":{},"unknownField":{"text":"\ud800"}}"#;

#[test]
fn a_repair_cannot_publish_if_its_final_guard_observes_a_new_backup() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    let backup = tree.root.join("state.json.bak");
    fs::write(&backup, ORIGINAL).unwrap();
    let result = publish(
        &path,
        None,
        NEXT,
        SaveKind::Recovered(ORIGINAL.into()),
        || {
            fs::write(&backup, b"{}").unwrap();
            true
        },
    );
    assert_eq!(result.unwrap_err().code(), "STORE_CHANGED");
    assert!(!path.exists());
    assert_eq!(fs::read(backup).unwrap(), b"{}");
}

#[test]
fn first_repair_refuses_either_replaced_input_and_preserves_the_only_valid_backup() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    let backup = tree.root.join("state.json.bak");
    let repair = || {
        publish(
            &path,
            Some(b"{"),
            NEXT,
            SaveKind::Recovered(ORIGINAL.into()),
            || true,
        )
    };
    fs::write(&path, "{").unwrap();
    assert!(repair().is_err());
    fs::write(&backup, NEXT).unwrap();
    assert!(repair().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"{");
    assert_eq!(fs::read(&backup).unwrap(), NEXT);
    fs::write(&backup, ORIGINAL).unwrap();
    fs::write(&path, "{}").unwrap();
    assert!(repair().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"{}");
    fs::write(&path, "{").unwrap();
    repair().unwrap();
    assert_eq!(fs::read(&path).unwrap(), NEXT);
    assert_eq!(fs::read(&backup).unwrap(), ORIGINAL);
}

#[test]
fn ordinary_and_acknowledged_saves_share_the_exact_revision_and_backup() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    let backup = tree.root.join("state.json.bak");
    fs::write(&path, ORIGINAL).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    publish(&path, Some(ORIGINAL), NEXT, SaveKind::Regular, || true).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), ORIGINAL);
    assert_eq!(fs::read(&path).unwrap(), NEXT);
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&backup).unwrap().mode() & 0o777, 0o600);
    let conflict = publish(&path, Some(ORIGINAL), b"{}", SaveKind::Regular, || true).unwrap_err();
    assert_eq!(conflict.code(), "STORE_CHANGED");
    assert!(!conflict.is_uncertain());
    publish(&path, Some(NEXT), b"{}", SaveKind::Acknowledged, || true).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), ORIGINAL);
    assert_eq!(fs::read(&path).unwrap(), b"{}");
}

#[test]
fn the_main_lock_and_prepublication_guard_preserve_the_original_revision() {
    let tree = Tree::new();
    let path = tree.root.join("custom");
    let dir = Directory::open(&tree.root).unwrap();
    let lock = dir.lock_named("custom.lock").unwrap();
    let busy = publish(&path, None, ORIGINAL, SaveKind::Regular, || true).unwrap_err();
    assert_eq!(busy.code(), "STORE_LOCK_BUSY");
    drop(lock);
    let refusal = publish(&path, None, ORIGINAL, SaveKind::Acknowledged, || false).unwrap_err();
    assert!(!refusal.is_uncertain());
    assert!(!path.exists());
    publish(&path, None, ORIGINAL, SaveKind::Acknowledged, || true).unwrap();
    assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
}

#[test]
fn classifies_the_real_publication_boundary_after_a_sync_or_rename_fault() {
    for (fault, uncertain) in [
        (Point::FileSync, false),
        (Point::AfterRename, true),
        (Point::DirectorySync, true),
    ] {
        let tree = Tree::new();
        let path = tree.root.join("state.json");
        publish(&path, None, ORIGINAL, SaveKind::Acknowledged, || true).unwrap();
        inject(move |point, _| {
            if point == fault {
                return Err(StoreError::io(std::io::Error::other(
                    "injected state publication fault",
                )));
            }
            Ok(())
        });
        let error =
            publish(&path, Some(ORIGINAL), NEXT, SaveKind::Acknowledged, || true).unwrap_err();
        assert_eq!(error.is_uncertain(), uncertain, "{fault:?}");
        assert_eq!(
            fs::read(&path).unwrap(),
            if uncertain { NEXT } else { ORIGINAL }
        );
        assert_eq!(tree.fd_count(), 0);
    }
}

#[test]
fn consuming_close_failures_release_custody_and_keep_the_correct_outcome() {
    for (role, uncertain) in [(CloseRole::Temporary, false), (CloseRole::Store, true)] {
        let tree = Tree::new();
        let path = tree.root.join("state.json");
        publish(&path, None, ORIGINAL, SaveKind::Acknowledged, || true).unwrap();
        faults::STATE.with(|state| state.borrow_mut().close = Some(role));
        let error =
            publish(&path, Some(ORIGINAL), NEXT, SaveKind::Acknowledged, || true).unwrap_err();
        assert!(error.has_unconfirmed_close());
        assert_eq!(error.is_uncertain(), uncertain);
        let expected = if uncertain { NEXT } else { ORIGINAL };
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(tree.fd_count(), 0);
        publish(&path, Some(expected), b"{}", SaveKind::Acknowledged, || {
            true
        })
        .unwrap();
    }
}
