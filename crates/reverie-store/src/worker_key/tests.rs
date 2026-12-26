use super::*;
use crate::faults;
use std::fs::{self, DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, symlink};

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let suffix = crate::worker_storage::instruction_temporary_name().unwrap();
        let root = std::env::temp_dir().join(format!("worker-key-{suffix}"));
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn read_only_open_does_not_create_an_issuer() {
    let base = Tree::new();
    let path = base.0.join("not-issued");
    assert!(WorkerKey::open_existing(&path).is_err());
    assert!(!path.exists());
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    assert!(WorkerKey::open_existing(&path).is_err());
    assert!(path.read_dir().unwrap().next().is_none());
    let created = WorkerKey::open(&path).unwrap();
    let existing = WorkerKey::open_existing(&path).unwrap();
    assert_eq!(created.instance_id(), existing.instance_id());
    assert_eq!(created.key(), existing.key());
}

#[test]
fn reopens_the_original_office_record_and_revokes_on_identical_inode_replacement() {
    let tree = Tree::new();
    let file = tree.0.join(KEY_FILE);
    let instance = "11111111-1111-4111-8111-111111111111";
    let expected = format!(
        r#"{{"version":1,"purpose":"reverie-docker-worker-key-v1","instanceId":"{instance}","key":"{}"}}"#,
        "6a".repeat(32)
    );
    let write = || {
        use std::io::Write;
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&file)
            .unwrap()
            .write_all(expected.as_bytes())
            .unwrap();
    };
    write();
    let mut key = WorkerKey::open(&tree.0).unwrap();
    assert_eq!(key.instance_id(), instance);
    assert_eq!(key.key(), Some(&[0x6a; 32]));
    assert_eq!(fs::read(&file).unwrap(), expected.as_bytes());
    let old = tree.0.join("displaced-key");
    fs::rename(&file, &old).unwrap();
    write();
    assert!(!key.current());
    assert!(key.key().is_none());
    assert!(key.same_on_disk());
    fs::rename(&old, &file).unwrap();
    assert!(!key.current());
    key.close().unwrap();
}

#[test]
fn creates_the_private_child_once_and_keeps_original_data_on_reopen() {
    let tree = Tree::new();
    let root = tree.0.join("docker-runtime");
    let mut first = WorkerKey::open(&root).unwrap();
    let file = root.join(KEY_FILE);
    let bytes = fs::read(&file).unwrap();
    let mut other = WorkerKey::open(&root).unwrap();
    assert_eq!(other.instance_id(), first.instance_id());
    assert_eq!(other.key(), first.key());
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    assert!(first.current());
    other.close().unwrap();
    first.close().unwrap();
}

#[test]
fn consuming_close_uncertainty_is_sticky_and_never_retries_the_original_handles() {
    let tree = Tree::new();
    let mut key = WorkerKey::open(&tree.0).unwrap();
    faults::STATE.with(|state| state.borrow_mut().close = Some(CloseRole::Data));
    assert!(key.close().unwrap_err().has_unconfirmed_close());
    assert!(!key.current());
    assert!(key.recovery_key().is_none());
    faults::STATE.with(|state| state.borrow_mut().close = Some(CloseRole::Data));
    assert!(key.close().unwrap_err().has_unconfirmed_close());
    faults::STATE.with(|state| assert_eq!(state.borrow().close, Some(CloseRole::Data)));
    faults::reset();
    assert!(WorkerKey::open(&tree.0).unwrap().current());
}

#[test]
fn failed_first_write_publishes_no_key_and_retry_can_initialize() {
    let tree = Tree::new();
    faults::STATE.with(|state| state.borrow_mut().fail_write = true);
    assert!(WorkerKey::open(&tree.0).is_err());
    faults::reset();
    assert_eq!(fs::read_dir(&tree.0).unwrap().count(), 0);
    let mut key = WorkerKey::open(&tree.0).unwrap();
    assert!(key.current());
    key.close().unwrap();
}

#[test]
fn an_aliased_data_directory_can_open_but_cannot_switch_the_held_key() {
    let original = Tree::new();
    let other = Tree::new();
    let aliases = Tree::new();
    let alias = aliases.0.join("data");
    symlink(&original.0, &alias).unwrap();
    let root = alias.join("docker-runtime");
    let mut key = WorkerKey::open(&root).unwrap();
    let other_root = other.0.join("docker-runtime");
    let mut other_key = WorkerKey::open(&other_root).unwrap();
    other_key.close().unwrap();
    fs::copy(root.join(KEY_FILE), other_root.join(KEY_FILE)).unwrap();
    fs::remove_file(&alias).unwrap();
    symlink(&other.0, &alias).unwrap();
    assert!(!key.current());
    assert!(key.same_on_disk());
    key.close().unwrap();
}
