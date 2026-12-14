use super::*;
use crate::faults::{self, Point};
use std::os::unix::fs::{PermissionsExt, symlink};

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let name = private_fs::random_name("board-store-test").unwrap();
        let root = std::env::temp_dir().join(name);
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        faults::reset();
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn exact_bytes_survive_a_write_and_a_second_writer_cannot_use_an_old_revision() {
    let tree = Tree::new();
    let path = tree.0.join(FILE);
    let first = Revision::load(&path).unwrap();
    let stale = Revision::load(&path).unwrap();
    assert_eq!(first.contents(), None);
    let wire = r#"{"version":1,"rev":1,"issues":[{"title":"left \ud800 and \udc00 alone"}]}"#;
    let committed = first.publish(wire).unwrap();
    assert_eq!(committed.rev(), 1);
    assert_eq!(
        committed.next(Some(0)),
        Err(RevisionRefusal::Conflict {
            current: 1,
            sent: 0
        })
    );
    assert_eq!(committed.contents(), Some(wire));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let error = stale
        .publish(r#"{"version":1,"rev":1,"issues":[]}"#)
        .err()
        .unwrap();
    assert_eq!(error.code(), StoreFault::Changed.code());
    assert!(!error.is_uncertain());
    assert_eq!(Revision::load(&path).unwrap().contents(), Some(wire));
}

#[test]
fn identical_bytes_on_a_new_inode_or_retargeted_directory_do_not_match_the_base() {
    let tree = Tree::new();
    let origin = tree.0.join("current");
    let actual = tree.0.join("first");
    let foreign = tree.0.join("second");
    for directory in [&actual, &foreign] {
        DirBuilder::new().mode(0o700).create(directory).unwrap();
    }
    symlink(&actual, &origin).unwrap();
    let path = origin.join(FILE);
    let one = r#"{"version":1,"rev":1,"issues":[]}"#;
    let two = r#"{"version":1,"rev":2,"issues":[]}"#;
    let committed = Revision::load(&path).unwrap().publish(one).unwrap();
    let replacement = actual.join("same-bytes");
    fs::write(&replacement, one).unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert_eq!(
        committed.publish(two).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    let fresh = Revision::load(&path).unwrap();
    fs::remove_file(&origin).unwrap();
    symlink(&foreign, &origin).unwrap();
    assert_eq!(
        fresh.publish(two).err().unwrap().code(),
        StoreFault::DirectoryRebound.code()
    );
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(actual.join(FILE)).unwrap(), one);
}

#[test]
fn interrupted_publication_requires_a_fresh_load_even_when_the_new_bytes_are_visible() {
    let tree = Tree::new();
    let path = tree.0.join(FILE);
    let first = Revision::load(&path).unwrap();
    let wire = r#"{"version":1,"rev":1,"issues":[]}"#;
    faults::STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            if point == Point::AfterRename {
                return Err(StoreError::io(std::io::Error::other(
                    "test interruption after rename",
                )));
            }
            Ok(())
        }));
    });
    let result = first.publish(wire).err().unwrap();
    assert!(result.is_uncertain());
    faults::reset();
    assert_eq!(
        first.publish(wire).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    assert_eq!(Revision::load(&path).unwrap().contents(), Some(wire));
}

#[test]
fn cannot_use_a_draft_to_skip_a_revision_and_can_read_the_legacy_number_format() {
    let tree = Tree::new();
    let path = tree.0.join(FILE);
    let wire = r#"{"version":1.0,"rev":1e0,"issues":[]}"#;
    fs::write(&path, wire).unwrap();
    let base = Revision::load(&path).unwrap();
    assert_eq!(base.rev(), 1);
    assert_eq!(base.contents(), Some(wire));
    assert_eq!(
        base.publish(r#"{"version":1,"rev":3,"issues":[]}"#)
            .err()
            .unwrap()
            .code(),
        StoreFault::Changed.code()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), wire);
}
