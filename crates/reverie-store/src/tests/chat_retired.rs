use super::{Point, Tree, faults, fs, inject};
use crate::StoreError;
use crate::chat_retired::{publish, read_wire};

#[test]
fn retains_the_exact_retirement_revision_and_refuses_a_stale_replacement() {
    let tree = Tree::new();
    let path = tree.root.join("chatrooms.json.retired.json");
    let original = r#"[{"sessionId":"old","rooms":[],"future":"\ud800"}]"#;
    let target = r#"[{"sessionId":"old","successorId":"new","rooms":[],"future":"\ud800"}]"#;
    assert_eq!(read_wire(&path).unwrap(), None);
    publish(&path, None, original).unwrap();
    let conflict = publish(&path, None, target).unwrap_err();
    assert_eq!(conflict.code(), "STORE_CHANGED");
    assert!(!conflict.is_uncertain());
    assert_eq!(read_wire(&path).unwrap().as_deref(), Some(original));
    publish(&path, Some(original), target).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), target);
}

#[test]
fn acknowledges_a_lost_rename_reply_without_publishing_again() {
    let tree = Tree::new();
    let path = tree.root.join("chatrooms.json.retired.json");
    let original = "[]";
    let target = r#"[{"sessionId":"old","successorId":"new","rooms":[]}]"#;
    publish(&path, None, original).unwrap();
    inject(|point, _| {
        if point == Point::AfterRename {
            return Err(StoreError::io(std::io::Error::other(
                "lost retirement reply",
            )));
        }
        Ok(())
    });
    assert!(
        publish(&path, Some(original), target)
            .unwrap_err()
            .is_uncertain()
    );
    publish(&path, Some(original), target).unwrap();
    faults::reset();
    assert_eq!(read_wire(&path).unwrap().as_deref(), Some(target));
}
