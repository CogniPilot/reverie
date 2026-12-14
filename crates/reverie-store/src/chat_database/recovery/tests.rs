use super::{Store, rebuild_from_archive};
use crate::chat_archive::{Archive, Week};
use std::{env, fs, path::PathBuf};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = crate::private_fs::random_uuid().unwrap();
        let dir = env::temp_dir().join(format!("chat-replay-{nonce}"));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn reconstructs_javascript_canonical_rows_and_keeps_the_receipt() {
    let fixture = Fixture::new();
    let journal = fixture.0.join("archive");
    let archive = Archive::new(journal.clone());
    let week = Week::parse("2026-W42").unwrap();
    archive.append(&week, &[
        r#"{"kind":"room","txn":"first","roomId":"room","archivedAt":5,"data":{"id":"room","name":"Office"}}"#.into(),
        r#"{"txn":"first","roomId":"room","archivedAt":6,"message":{"id":"m","roomId":"room","at":1.50e0,"text":"\ud800","9":"later","2":"earlier"}}"#.into(),
        r#"{"kind":"void","txn":"second","archivedAt":8}"#.into(),
        r#"{"txn":"second","roomId":"room","archivedAt":7,"message":{"id":"other","at":2,"text":"Discard this post"}}"#.into(),
        "{torn".into(),
    ]).unwrap();
    let path = fixture.0.join("rebuilt.db");
    let report = rebuild_from_archive(&journal, &path).unwrap();
    assert_eq!(report.counts.messages, 1);
    assert_eq!(report.torn_lines, 1);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.message("room", "m").unwrap().unwrap(),
        r#"{"2":"earlier","9":"later","id":"m","roomId":"room","at":1.5,"text":"\ud800"}"#,
    );
    assert_eq!(
        reopened
            .committed_txns(&["first".into(), "second".into()])
            .unwrap(),
        ["first"],
    );
}
