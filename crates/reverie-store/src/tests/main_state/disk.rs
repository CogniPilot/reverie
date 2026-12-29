use super::{NEXT, ORIGINAL, Point, Tree, faults, fs, inject};
use crate::main_state::{CheckedBase, DiskLaunch, MainStatePublication, StateOrigin};
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn first_save_prepares_only_the_original_directory_walk() {
    let tree = Tree::new();
    let parent = tree.root.join("first");
    let other = tree.root.join("elsewhere");
    let root = parent.join("second");
    let path = root.join("state.json");
    let mut writer = MainStatePublication::new(path.clone());
    assert_eq!(writer.open("{}").unwrap().origin, StateOrigin::New);
    assert!(!parent.exists());
    fs::create_dir(&other).unwrap();
    symlink(&other, &parent).unwrap();
    assert!(writer.prepare_directory().is_err());
    assert!(!other.join("second").exists());
    fs::remove_file(&parent).unwrap();
    writer.prepare_directory().unwrap();
    for dir in [&parent, &root] {
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    writer.prepare_write(&path).unwrap().save(NEXT).unwrap();
    writer.record_acknowledged(String::from_utf8(NEXT.to_vec()).unwrap());
    fs::rename(&root, other.join("retained")).unwrap();
    writer.prepare_directory().unwrap();
    assert!(writer.prepare_write(&path).unwrap().save(ORIGINAL).is_err());
    assert!(!root.exists());
}

#[test]
fn startup_and_explicit_recovery_reject_aliases_and_unsafe_parents() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    let other = tree.root.join("other");
    let backup = tree.root.join("state.json.bak");
    fs::write(&other, ORIGINAL).unwrap();
    symlink(&other, &path).unwrap();
    fs::write(&backup, NEXT).unwrap();
    let mut owner = MainStatePublication::new(path.clone());
    assert_eq!(owner.open("{}").unwrap().origin, StateOrigin::HeldBackup);
    assert!(owner.prepare_write(&path).is_err());
    fs::remove_file(&path).unwrap();
    assert!(owner.restore_backup("{}", &Default::default()).is_err());
    symlink(&tree.root, tree.root.join("alias")).unwrap();
    let mut through_alias = MainStatePublication::new(tree.root.join("alias/state.json"));
    assert_eq!(through_alias.open("{}").unwrap().origin, StateOrigin::Held);
    assert_eq!(fs::read(other).unwrap(), ORIGINAL);
}

#[test]
fn a_missing_directory_is_vacant_until_opening_the_writer_succeeds() {
    let tree = Tree::new();
    let path = tree.root.join("new/custom.json");
    let mut owner = MainStatePublication::new(path.clone());
    assert_eq!(owner.open("{}").unwrap().origin, StateOrigin::New);
    assert!(!path.exists());
    assert!(
        owner
            .select_stopped_launch(&[u16::from(b'a')], Some("{}"), None)
            .is_err()
    );
    assert!(owner.check_launch(&[], DiskLaunch::Original(None)).is_ok());
    assert!(
        owner
            .check_launch(&[], DiskLaunch::Original(Some("{}")))
            .is_err()
    );
    assert!(owner.open("{}").is_err());
    fs::create_dir(tree.root.join("new")).unwrap();
    fs::write(&path, NEXT).unwrap();
    assert!(
        owner
            .select_stopped_launch(&[u16::from(b'a')], None, None)
            .is_err()
    );
    assert!(owner.prepare_write(&path).unwrap().save(ORIGINAL).is_err());
    assert_eq!(fs::read(path).unwrap(), NEXT);
}

#[test]
fn explicit_selection_preserves_a_custom_backup_and_invalidates_old_retirement() {
    let tree = Tree::new();
    let path = tree.root.join("custom");
    let backup = tree.root.join("custom.bak");
    fs::write(&path, ORIGINAL).unwrap();
    fs::write(&backup, NEXT).unwrap();
    let mut owner = MainStatePublication::new(path.clone());
    let active = owner.open("{}").unwrap();
    let old = owner
        .select_stopped_launch(&[u16::from(b'a')], None, None)
        .unwrap();
    owner.restore_backup("{}", &active.metadata).unwrap();
    assert!(owner.check_stopped(Some(&old)).is_err());
    let write = owner.prepare_write(&path).unwrap();
    fs::write(&backup, b"{}").unwrap();
    assert!(write.save(NEXT).is_err());
    assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
    fs::write(&backup, NEXT).unwrap();
    write.save(b"{}").unwrap();
    assert_eq!(fs::read(&backup).unwrap(), NEXT);
    owner.record_acknowledged("{}".into());
    owner.prepare_write(&path).unwrap().save(ORIGINAL).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), b"{}");
}

#[test]
fn a_replacement_after_read_cannot_supply_a_new_revision_for_the_loaded_state() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = MainStatePublication::new(path.clone());
    inject(|point, root| {
        if point == Point::AfterDataRead {
            let other = root.join("foreign");
            fs::write(&other, br#"{"sessions":{},"foreign":true}"#).unwrap();
            fs::rename(other, root.join("state.json")).unwrap();
        }
        Ok(())
    });
    let loaded = owner.open("{}").unwrap();
    faults::reset();
    assert_eq!(loaded.origin, StateOrigin::Main);
    assert!(loaded.metadata.json().contains("unknownField"));
    assert!(!loaded.metadata.json().contains("foreign"));
    assert!(owner.check_launch(&[], DiskLaunch::Original(None)).is_err());
    assert!(
        owner
            .select_stopped_launch(&[u16::from(b'a')], None, None)
            .is_err()
    );
    assert!(owner.prepare_write(&path).unwrap().save(NEXT).is_err());
    assert_eq!(
        fs::read(path).unwrap(),
        br#"{"sessions":{},"foreign":true}"#
    );
}

#[test]
fn stopped_reconciliation_is_one_use_and_bound_to_the_writer_and_its_acknowledgement() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = MainStatePublication::new(path.clone());
    owner.open("{}").unwrap();
    let mut other = MainStatePublication::new(path.clone());
    other.open("{}").unwrap();
    let proof = owner
        .select_stopped_launch(&[u16::from(b'a')], None, None)
        .unwrap();
    assert!(
        other
            .select_stopped_launch(&[u16::from(b'a')], None, Some(&proof))
            .is_err()
    );
    let foreign = other.prepare_write(&path).unwrap();
    assert!(
        foreign
            .publish_checked(NEXT, CheckedBase::Reconcile(&proof), || true)
            .is_err()
    );
    let write = owner.prepare_write(&path).unwrap();
    write
        .publish_checked(NEXT, CheckedBase::Reconcile(&proof), || {
            owner.check_stopped(Some(&proof)).is_ok()
        })
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), NEXT);
    assert!(owner.check_stopped(None).is_err());
    owner.check_stopped(Some(&proof)).unwrap();
    // Simulate an exact reappearance of the prior bytes. A consumed write
    // cannot publish twice even if the disk comparison would now pass.
    fs::write(&path, ORIGINAL).unwrap();
    assert!(
        write
            .publish_checked(NEXT, CheckedBase::Reconcile(&proof), || true)
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
    let again = owner
        .select_stopped_launch(&[u16::from(b'a')], None, Some(&proof))
        .unwrap();
    owner.record_acknowledged(String::from_utf8(ORIGINAL.to_vec()).unwrap());
    assert!(owner.check_stopped(Some(&again)).is_err());
    assert!(owner.check_stopped(Some(&proof)).is_err());
}

#[test]
fn retirement_refuses_ambiguous_or_unreadable_files_even_after_an_acknowledgement() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = MainStatePublication::new(path.clone());
    owner.open("{}").unwrap();
    owner.check_launch(&[], DiskLaunch::Original(None)).unwrap();
    fs::write(&path, NEXT).unwrap();
    assert!(owner.check_launch(&[], DiskLaunch::Original(None)).is_err());
    owner.check_launch(&[], DiskLaunch::Retired).unwrap();
    for bytes in [
        br#"{"sessions":{},"sessions":{}}"#.as_slice(),
        br#"{"__providerLaunchIntentsV1":{"version":1,"kind":"unconfirmed","rows":{}}}"#,
        b"\xff",
    ] {
        fs::write(&path, bytes).unwrap();
        assert!(owner.check_launch(&[], DiskLaunch::Retired).is_err());
    }
}
