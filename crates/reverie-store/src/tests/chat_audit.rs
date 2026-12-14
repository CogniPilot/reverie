use super::Tree;
use crate::chat_audit::{append, mutate};
use std::fs;

const ORIGINAL: &str = r#"{"id":"m","roomId":"r","at":1,"from":{"kind":"user","name":"Owner","mark":"owner_typed"},"to":"all","text":"old\udc00","replyTo":"earlier","attachments":[{"name":"note"}]}"#;
const TOMBSTONE: &str = r#"{"id":"m","roomId":"r","at":1,"from":{"kind":"user","name":"Owner","mark":"owner_typed"},"to":"all","text":"","deleted":{"at":2,"by":"owner","byRank":40,"attachments":[{"name":"note"}]}}"#;

fn request(message: &str, action: &str) -> String {
    format!(r#"{{"message":{message},"action":{action},"at":2}}"#)
}

#[test]
fn delete_audits_the_original_bytes_before_returning_a_tombstone() {
    let tree = Tree::new();
    let file = tree.root.join("chat.audit.jsonl");
    let delete = request(ORIGINAL, r#"{"kind":"delete","by":"owner","rank":40}"#);
    assert_eq!(
        mutate(&file, &delete).unwrap(),
        format!(r#"{{"message":{TOMBSTONE}}}"#)
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        format!(r#"{{"at":2,"action":"delete","roomId":"r","by":"owner","message":{ORIGINAL}}}"#)
            + "\n"
    );
}

#[test]
fn restore_uses_the_newest_valid_audit_record_and_preserves_a_torn_tail() {
    let tree = Tree::new();
    let file = tree.root.join("chat.audit.jsonl");
    let stale = ORIGINAL.replace("old", "stale");
    let foreign = ORIGINAL.replace(r#""roomId":"r""#, r#""roomId":"other""#);
    let mut existing = String::new();
    for message in [
        stale.as_str(),
        ORIGINAL,
        &foreign,
        r#"{"id":"m","roomId":"r"}"#,
    ] {
        existing.push_str(&format!(
            r#"{{"action":"delete","roomId":"r","message":{message}}}"#
        ));
        existing.push('\n');
    }
    existing.push_str(r#"{"unfinished""#);
    fs::write(&file, &existing).unwrap();
    let restore = request(TOMBSTONE, r#"{"kind":"restore","by":"owner"}"#);
    assert_eq!(
        mutate(&file, &restore).unwrap(),
        format!(r#"{{"message":{ORIGINAL}}}"#)
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        existing
            + "\n"
            + r#"{"at":2,"action":"restore","roomId":"r","by":"owner","messageId":"m"}"#
            + "\n"
    );
}

#[test]
fn a_refused_edit_or_unchanged_edit_does_not_create_an_audit_file() {
    let tree = Tree::new();
    let file = tree.root.join("chat.audit.jsonl");
    let refused = request(TOMBSTONE, r#"{"kind":"edit","by":"owner","text":"new"}"#);
    assert_eq!(
        mutate(&file, &refused).unwrap(),
        r#"{"code":"CONFLICT","error":"That message was deleted"}"#
    );
    let unchanged = request(
        ORIGINAL,
        r#"{"kind":"edit","by":"owner","text":"old\udc00 "}"#,
    );
    assert_eq!(mutate(&file, &unchanged).unwrap(), r#"{"unchanged":true}"#);
    assert!(!file.exists());
    let changed = request(
        ORIGINAL,
        r#"{"kind":"edit","by":"owner","text":"new\ud800"}"#,
    );
    let reply = mutate(&file, &changed).unwrap();
    assert!(reply.contains(r#""text":"new\ud800""#));
    assert!(reply.contains(r#""replyTo":"earlier""#));
    assert!(!reply.contains("owner_typed"));
}

#[test]
fn concurrent_appends_keep_individual_json_lines() {
    let tree = Tree::new();
    let file = tree.root.join("chat.audit.jsonl");
    std::thread::scope(|scope| {
        for index in 0..8 {
            let file = &file;
            scope.spawn(move || append(file, &format!(r#"{{"sequence":{index}}}"#)).unwrap());
        }
    });
    let text = fs::read_to_string(&file).unwrap();
    let mut rows: Vec<_> = text.lines().collect();
    rows.sort_unstable();
    assert_eq!(
        rows,
        (0..8)
            .map(|index| format!(r#"{{"sequence":{index}}}"#))
            .collect::<Vec<_>>()
    );
}
