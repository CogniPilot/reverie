use super::*;
use crate::chat_cursors::CursorFile::{Digest, Seen};
use crate::chat_cursors::{Cursors, Mark, SeenRow};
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

#[test]
fn seen_requires_the_returned_identity_and_advances_same_time_by_room_order() {
    let cursor = Cursors::new(Seen, None);
    let first = SeenRow {
        id: "z-first".to_owned(),
        at: 100.,
    };
    let later = SeenRow {
        id: "b-later".to_owned(),
        at: 100.,
    };
    let unreturned = SeenRow {
        id: "a-hidden".to_owned(),
        at: 101.,
    };
    let rows = [first, later, unreturned];
    assert!(!cursor.seen("session", "room", &rows, &["unknown".to_owned()]));
    assert!(cursor.seen("session", "room", &rows, &["z-first".to_owned()]));
    assert!(cursor.seen(
        "session",
        "room",
        &rows,
        &["b-later".to_owned(), "z-first".to_owned()]
    ));
    assert_eq!(cursor.get("session", "room").unwrap().message_id, "b-later");
    assert!(!cursor.seen("session", "room", &rows, &["z-first".to_owned()]));
    assert!(!cursor.seen("session", "room", &rows[..1], &["z-first".to_owned()]));
    assert_eq!(cursor.get("session", "room").unwrap().at, 100.);
}

#[test]
fn digest_ties_require_the_observed_current_message_and_board_keeps_exact_versions() {
    let cursor = Cursors::new(Digest, None);
    let mark = |message_id: &str| Mark {
        message_id: message_id.to_owned(),
        at: 100.,
    };
    assert!(cursor.digest_room("session", "room", mark("a"), None));
    assert!(!cursor.digest_room("session", "room", mark("b"), Some("stale")));
    assert!(cursor.digest_room("session", "room", mark("b"), Some("a")));
    assert!(!cursor.digest_room("session", "room", mark("b"), Some("b")));
    assert!(cursor.digest_board("session", 100., &["v1".to_owned()]));
    assert!(cursor.digest_board("session", 100., &["v2".to_owned()]));
    assert!(!cursor.digest_board("session", 99., &["v1".to_owned()]));
    assert_eq!(cursor.board("session").unwrap().versions, ["v2"]);
}

#[test]
fn native_writer_debounces_and_preserves_the_legacy_document() {
    let tree = Tree::new();
    let before =
        br#"{"10":{"7":{"messageId":"old","at":2}},"2":{"0":{"messageId":"same","at":1}}}"#;
    Seen.save(&tree.root, "missing", before).unwrap();
    let cursor = Cursors::new(Seen, Some(tree.root.clone()));
    cursor.load();
    let rows = [SeenRow {
        id: "new".to_owned(),
        at: 3.,
    }];
    assert!(cursor.seen("10", "7", &rows, &["new".to_owned()]));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if Seen
            .read(&tree.root)
            .is_ok_and(|snapshot| snapshot.bytes != before)
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "debounced save did not run"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let active = Seen.read(&tree.root).unwrap();
    assert_eq!(
        active.bytes,
        br#"{"2":{"0":{"messageId":"same","at":1}},"10":{"7":{"messageId":"new","at":3}}}"#
    );
    cursor.forget(None, Some("7"));
    cursor.flush();
    let reloaded = Cursors::new(Seen, Some(tree.root.clone()));
    reloaded.load();
    assert!(reloaded.get("10", "7").is_none());
    assert_eq!(reloaded.get("2", "0").unwrap().message_id, "same");
}
