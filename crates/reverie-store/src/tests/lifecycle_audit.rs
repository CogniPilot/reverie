use super::Tree;
use crate::office_sessions::lifecycle_audit::{self, Query};
use std::{fs, sync::Barrier, thread};

#[test]
fn concurrent_trim_and_append_preserve_the_new_event() {
    let fixture = Tree::new();
    let file = fixture.root.join("session-lifecycle.jsonl");
    let old = "{\"ts\":1,\"event\":\"started\",\"sessionId\":\"old\"}\n";
    fs::write(&file, old.repeat(10_001)).unwrap();
    let start = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            lifecycle_audit::trim(&file).unwrap();
        });
        start.wait();
        lifecycle_audit::append(
            &file,
            r#"{"ts":2,"event":"exit","sessionId":"new","exitCode":0}"#,
        )
        .unwrap();
    });
    let query = Query {
        limit: Some(1.0),
        ..Query::default()
    };
    let newest = lifecycle_audit::query(&file, &query).unwrap();
    assert_eq!(
        newest,
        r#"[{"ts":2,"event":"exit","sessionId":"new","exitCode":0}]"#
    );
    assert!((8_000..=8_001).contains(&fs::read_to_string(&file).unwrap().lines().count()));
}
