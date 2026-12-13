use super::*;
use crate::chat_cursors::CursorFile::{Digest, Seen};
use std::os::unix::fs::MetadataExt;

const ONE: &[u8] =
    br#"{"z":{"r":{"messageId":"m","at":1}},"a":{"\u0000board":{"messageId":"x","at":2}}}"#;

#[test]
fn restart_preserves_order_and_replay_does_not_replace_a_file() {
    let tree = Tree::new();
    let path = &tree.root;
    let first = Seen.read(path).unwrap();
    let revision = Seen.save(path, &first.revision(), ONE).unwrap();
    assert_eq!(Seen.read(path).unwrap().bytes, ONE);
    let name = path.join("chat-last-seen.json");
    let original = fs::metadata(&name).unwrap();
    assert_eq!(original.mode() & 0o777, 0o600);
    assert_eq!(Seen.save(path, &first.revision(), ONE).unwrap(), revision);
    assert_eq!(fs::metadata(name).unwrap().ino(), original.ino());
    assert_eq!(Digest.read(path).unwrap().revision(), "missing");
    assert!(Seen.save(path, "missing", b"{}").is_err());
    Seen.save(path, &revision, b"{}").unwrap();
    assert!(Seen.save(path, &revision, ONE).is_err());
    assert_eq!(Seen.read(path).unwrap().bytes, b"{}");
}

#[test]
fn reject_invalid_data_and_foreign_destinations() {
    let tree = Tree::new();
    let path = &tree.root;
    assert!(Digest.save(path, "missing", br#"{"s":{"r":{}}}"#).is_err());
    let leaf = path.join("chat-digest-cursor.json");
    tree.write(ONE);
    std::os::unix::fs::symlink(tree.data(), &leaf).unwrap();
    assert!(Digest.save(path, "missing", ONE).is_err());
    assert!(leaf.is_symlink());
    fs::remove_file(&leaf).unwrap();
    fs::rename(tree.data(), &leaf).unwrap();
    let revision = Digest.read(path).unwrap().revision();
    fs::write(&leaf, b"broken").unwrap();
    assert!(Digest.save(path, &revision, b"{}").is_err());
    assert_eq!(fs::read(leaf).unwrap(), b"broken");
}

#[test]
fn uncertain_publication_is_observable_after_restart() {
    let tree = Tree::new();
    inject(|point, _| {
        if point == Point::DirectorySync {
            Err(injected())
        } else {
            Ok(())
        }
    });
    assert!(
        Seen.save(&tree.root, "missing", ONE)
            .unwrap_err()
            .is_uncertain()
    );
    faults::reset();
    let fresh = Seen.read(&tree.root).unwrap();
    assert_eq!(fresh.bytes, ONE);
    assert_eq!(
        Seen.save(&tree.root, "missing", ONE).unwrap(),
        fresh.revision()
    );
}
