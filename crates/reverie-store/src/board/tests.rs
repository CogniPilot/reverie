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

fn wire(rev: &str, issues: &str) -> String {
    format!(
        r#"{{"version":1,"rev":{rev},"issues":{issues},"milestones":[],"wins":[],"blockers":[],"decisions":[],"agents":{{}},"marks":[],"plans":{{}}}}"#
    )
}

fn draft(rev: &str) -> Draft {
    Draft::parse(wire(rev, "[]")).unwrap()
}

#[test]
fn exact_bytes_survive_a_write_and_a_second_writer_cannot_use_an_old_revision() {
    let tree = Tree::new();
    let path = tree.0.join(FILE);
    let first = Revision::load(&path).unwrap();
    let stale = Revision::load(&path).unwrap().revision;
    assert_eq!(first.view, None);
    let wire = wire(
        "1",
        r#"[{"id":"i-1","title":"left \ud800 and \udc00 alone","status":"todo","createdAt":0,"updatedAt":0}]"#,
    );
    let committed = first
        .revision
        .publish(&Draft::parse(wire.clone()).unwrap())
        .unwrap();
    assert_eq!(committed.rev(), 1);
    assert_eq!(
        committed.next(Some(0)),
        Err(RevisionRefusal::Conflict {
            current: 1,
            sent: 0
        })
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), wire);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let error = stale.publish(&draft("1")).err().unwrap();
    assert_eq!(error.code(), StoreFault::Changed.code());
    assert!(!error.is_uncertain());
    let view = Revision::load(&path).unwrap().view.unwrap();
    assert!(view.contains(r#"left \ud800 and \udc00 alone"#));
    assert!(view.contains(r#""scale":"day""#));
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
    let one = draft("1");
    let two = draft("2");
    let committed = Revision::load(&path)
        .unwrap()
        .revision
        .publish(&one)
        .unwrap();
    let replacement = actual.join("same-bytes");
    fs::write(&replacement, one.as_str()).unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert_eq!(
        committed.publish(&two).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    let fresh = Revision::load(&path).unwrap().revision;
    fs::remove_file(&origin).unwrap();
    symlink(&foreign, &origin).unwrap();
    assert_eq!(
        fresh.publish(&two).err().unwrap().code(),
        StoreFault::DirectoryRebound.code()
    );
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(actual.join(FILE)).unwrap(), one.as_str());
}

#[test]
fn interrupted_publication_requires_a_fresh_load_even_when_the_new_bytes_are_visible() {
    let tree = Tree::new();
    let path = tree.0.join(FILE);
    let first = Revision::load(&path).unwrap().revision;
    let one = draft("1");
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
    assert!(first.publish(&one).err().unwrap().is_uncertain());
    faults::reset();
    assert_eq!(
        first.publish(&one).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    assert_eq!(Revision::load(&path).unwrap().revision.rev(), 1);
}

#[test]
fn cannot_use_a_draft_to_skip_a_revision_and_can_read_the_legacy_number_format() {
    let tree = Tree::new();
    let path = tree.0.join(FILE);
    let wire = wire("1e0", "[]").replace("\"version\":1,", "\"version\":1.0,");
    fs::write(&path, &wire).unwrap();
    let base = Revision::load(&path).unwrap().revision;
    assert_eq!(base.rev(), 1);
    assert_eq!(
        base.publish(&draft("3")).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), wire);
}

#[test]
fn refuses_invalid_committed_fields_and_preserves_the_file() {
    let tree = Tree::new();
    let path = tree.0.join(FILE);
    let invalid = wire("1", r#"[{"id":"malformed"}]"#);
    fs::write(&path, &invalid).unwrap();
    assert_eq!(
        Revision::load(&path).err().unwrap().code(),
        StoreFault::PrivateFile.code()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
}

#[test]
fn owner_card_rechecks_revocation_after_auditing_and_fences_a_prior_paired_writer() {
    use reverie_contracts::board_state::cards::{Command, Kind};
    use std::cell::Cell;

    let tree = Tree::new();
    let file = tree.0.join(FILE);
    let old = Revision::load(&file).unwrap().revision;
    let create =
        Command::parse(Kind::Create, r#"{"ifRev":0,"title":"A \ud800 card"}"#, true).unwrap();
    let checks = Cell::new(0);
    let result = write_owner_change(
        &tree.0,
        OwnerChange::Card(&create),
        None,
        &[],
        1,
        || Some(()),
        |_| {
            checks.set(checks.get() + 1);
            checks.get() == 1
        },
    )
    .unwrap();
    assert_eq!(result.unwrap_err().status, 401);
    assert_eq!(checks.get(), 2);
    assert!(!file.exists());

    let receipt = write_owner_change(
        &tree.0,
        OwnerChange::Card(&create),
        None,
        &[],
        2,
        || Some(()),
        |_| true,
    )
    .unwrap()
    .unwrap();
    assert!(receipt.contains(r#"A \ud800 card"#));
    assert!(
        fs::read_to_string(&file)
            .unwrap()
            .contains(r#"A \ud800 card"#)
    );
    assert_eq!(
        old.publish(&draft("1")).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    assert_eq!(Revision::load(&file).unwrap().revision.rev(), 1);
}
