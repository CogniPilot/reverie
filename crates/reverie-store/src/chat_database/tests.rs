use super::{
    Batch, IndexText, Journal, MessageRecord, RoomRecord, Store, WindowInput, WindowMessage,
    WindowRoom,
    journaled::{JournalOutcome, JournalPlan},
};
use crate::{chat_archive::Archive, chat_journal::audit_json};
use std::{collections::HashSet, env, fs, path::PathBuf};

mod attachments;
mod message_edit;
mod room_management;
mod room_retirement;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = crate::private_fs::random_uuid().unwrap();
        let dir = env::temp_dir().join(format!("chat-database-{nonce}"));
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
fn a_native_post_voids_its_archive_entry_if_the_room_changed_before_commit() {
    use super::office_rooms::{Author, LiveChat, Post};
    use crate::chat_archive::read_files;
    use crate::chat_journal::unvoided_transactions;

    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    store
        .db
        .execute(
            "INSERT INTO rooms VALUES (?1, ?2)",
            ["room", r#"{"id":"room","name":"Office","createdAt":1}"#],
        )
        .unwrap();
    let result = LiveChat::new(fixture.0.clone())
        .append(
            "room",
            serde_json::from_str(r#"{"text":"Held during archive"}"#).unwrap(),
            Author {
                id: "owner",
                name: &"Owner".encode_utf16().collect::<Vec<_>>(),
                owner: true,
            },
            1_767_578_800_000,
            |_| {
                store
                    .db
                    .execute(
                        "UPDATE rooms SET data = ?1 WHERE id = 'room'",
                        [r#"{"id":"room","name":"Office","createdAt":1,"archivedAt":2}"#],
                    )
                    .unwrap();
                Some(())
            },
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(result, Post::Refused));
    assert_eq!(store.counts().unwrap().messages, 0);
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert!(unvoided_transactions(journal).unwrap().is_empty());
}

#[test]
fn a_native_dm_reply_is_voided_if_its_target_is_cleared_during_admission() {
    use super::office_rooms::{Author, LiveChat, Post};
    use crate::chat_archive::read_files;
    use crate::chat_journal::unvoided_transactions;

    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    let room = serde_json::json!({
        "id":"dm", "name":"", "createdAt":1, "kind":"dm", "dm":["user","employee"],
        "members":[{"sessionId":"employee","lastName":"Peer"}],
    });
    store
        .db
        .execute("INSERT INTO rooms VALUES ('dm', ?1)", [room.to_string()])
        .unwrap();
    store.db.execute(
        "INSERT INTO messages VALUES ('dm', 'first', 2, ?1)",
        [r#"{"id":"first","roomId":"dm","at":2,"text":"Keep the agent's view","from":{"kind":"agent","name":"Peer","sessionId":"employee"}}"#],
    ).unwrap();
    let mut cleared = room;
    cleared["ownerHistoryAfter"] = serde_json::json!({"owner":2});
    let result = LiveChat::new(fixture.0.clone())
        .append(
            "dm",
            serde_json::from_str(r#"{"text":"Reply","replyTo":"first"}"#).unwrap(),
            Author {
                id: "owner",
                name: &"Owner".encode_utf16().collect::<Vec<_>>(),
                owner: true,
            },
            1_767_578_800_000,
            |_| {
                store
                    .db
                    .execute(
                        "UPDATE rooms SET data = ?1 WHERE id = 'dm'",
                        [cleared.to_string()],
                    )
                    .unwrap();
                Some(())
            },
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(result, Post::Refused));
    assert_eq!(store.counts().unwrap().messages, 1);
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert!(unvoided_transactions(journal).unwrap().is_empty());
}

#[test]
fn a_clear_refuses_to_hide_a_message_committed_during_admission() {
    use super::office_rooms::{Audience, ClearHistory, LiveChat, history};
    use crate::chat_archive::read_files;
    use crate::chat_journal::unvoided_transactions;

    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    let room = serde_json::json!({
        "id":"dm", "name":"", "createdAt":1, "kind":"dm", "dm":["user","employee"],
        "members":[{"sessionId":"employee","lastName":"Peer"}], "ownerHistoryAfter":{"owner":0,"viewer":42},
    });
    store
        .db
        .execute("INSERT INTO rooms VALUES ('dm', ?1)", [room.to_string()])
        .unwrap();
    let insert = |id: &str, at: i64| {
        let message = serde_json::json!({
            "id":id, "roomId":"dm", "at":at, "text":"Keep visible",
            "from":{"kind":"agent","name":"Peer","sessionId":"employee"},
        });
        store
            .db
            .execute(
                "INSERT INTO messages VALUES ('dm', ?1, ?2, ?3)",
                rusqlite::params![id, at, message.to_string()],
            )
            .unwrap();
    };
    insert("first", 1);
    let outcome = LiveChat::new(fixture.0.clone())
        .clear_primary_history(
            "dm",
            1_767_578_800_000,
            |_| {
                insert("later", 2);
                Some(())
            },
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(outcome, ClearHistory::Refused));
    let record: String = store
        .db
        .query_row("SELECT data FROM rooms WHERE id = 'dm'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&record).unwrap(),
        room
    );
    let view = history(&fixture.0, "dm", Audience::PrimaryOwner)
        .unwrap()
        .unwrap();
    assert_eq!(view.history_after, Some(0));
    assert_eq!(view.messages.len(), 2);
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert!(unvoided_transactions(journal).unwrap().is_empty());
}

#[test]
fn opening_a_direct_conversation_voids_its_record_if_seat_authority_changes() {
    use super::office_rooms::{DirectOpened, LiveChat};
    use crate::chat_archive::read_files;
    use crate::chat_journal::unvoided_transactions;

    let fixture = Fixture::new();
    let mut chat = LiveChat::new(fixture.0.clone());
    let name = "Peer".encode_utf16().collect::<Vec<_>>();
    let rejected = chat
        .open_primary_direct(
            "peer",
            &name,
            1_767_578_800_000,
            |_| Some(()),
            |_, ()| false,
        )
        .unwrap();
    assert!(matches!(rejected, DirectOpened::Changed));
    assert_eq!(
        Store::open(&fixture.0.join("chat.db"))
            .unwrap()
            .counts()
            .unwrap()
            .rooms,
        0
    );
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert!(unvoided_transactions(journal).unwrap().is_empty());
}

#[test]
fn opening_a_direct_conversation_preserves_an_archive_awaiting_restoration() {
    use super::office_rooms::LiveChat;

    let fixture = Fixture::new();
    let archive = fixture.0.join("chat-archive");
    fs::create_dir(&archive).unwrap();
    let sentinel = archive.join("kept");
    fs::write(&sentinel, "restore me").unwrap();
    assert!(
        LiveChat::new(fixture.0.clone())
            .open_primary_direct("peer", &[], 1_767_578_800_000, |_| Some(()), |_, ()| true)
            .is_err()
    );
    assert!(!fixture.0.join("chat.db").exists());
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "restore me");
}

#[test]
fn office_catalog_refuses_unimported_future_and_linked_room_stores() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let file = root.join("chat.db");
    assert!(super::office_rooms::list(root).unwrap().is_empty());
    fs::write(root.join("chatrooms.json"), "{}").unwrap();
    assert!(super::office_rooms::list(root).is_err());

    let store = Store::open(&file).unwrap();
    assert!(super::office_rooms::list(root).unwrap().is_empty());
    store
        .db
        .execute(
            "UPDATE meta SET value = '99' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
    assert!(super::office_rooms::list(root).is_err());
    store
        .db
        .execute(
            "UPDATE meta SET value = '1' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
    drop(store);

    let target = root.join("moved.db");
    fs::rename(&file, &target).unwrap();
    std::os::unix::fs::symlink(&target, &file).unwrap();
    assert!(super::office_rooms::list(root).is_err());
}

#[test]
fn granted_channel_catalog_keeps_order_without_reading_ungranted_rooms() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    for (id, data) in [
        ("first", r#"{"id":"first","name":"First","createdAt":100}"#),
        (
            "second",
            r#"{"id":"second","name":"Second","createdAt":100}"#,
        ),
        ("dm", r#"{"id":"dm","name":"","createdAt":200,"kind":"dm"}"#),
        ("ungranted", r#"{"id":"ungranted","name":null}"#),
    ] {
        store
            .db
            .execute("INSERT INTO rooms VALUES (?1, ?2)", [id, data])
            .unwrap();
    }
    let granted = HashSet::from(["second".to_owned(), "first".to_owned()]);
    let selected = super::office_rooms::selected(&fixture.0, &granted).unwrap();
    assert_eq!(
        selected
            .iter()
            .map(|room| room.id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert!(super::office_rooms::all_current(&fixture.0, &granted).unwrap());
    let denied = HashSet::from(["dm".to_owned(), "missing".to_owned()]);
    assert!(
        super::office_rooms::selected(&fixture.0, &denied)
            .unwrap()
            .is_empty()
    );
    assert!(!super::office_rooms::all_current(&fixture.0, &denied).unwrap());
    assert!(super::office_rooms::list(&fixture.0).is_err());
}

#[test]
fn office_history_reads_the_latest_two_hundred_and_preserves_javascript_text() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    store
        .db
        .execute(
            "INSERT INTO rooms VALUES (?1, ?2)",
            [
                "room",
                r#"{"id":"room","name":"Office","createdAt":10,"members":[]}"#,
            ],
        )
        .unwrap();
    for at in 0..203 {
        let id = format!("m{at:03}");
        let message = format!(
            r#"{{"id":"{id}","roomId":"room","at":{at},"text":"Message \ud800","from":{{"kind":"human","name":"Guest","humanId":"guest","access":"limited","sessionId":"internal"}}}}"#
        );
        store
            .db
            .execute(
                "INSERT INTO messages VALUES ('room',?1,?2,?3)",
                rusqlite::params![id, at, message],
            )
            .unwrap();
    }
    let page =
        super::office_rooms::history(&fixture.0, "room", super::office_rooms::Audience::Shared)
            .unwrap()
            .unwrap();
    let wire = serde_json::to_string(&page.messages).unwrap();
    assert_eq!(page.messages.len(), 200);
    assert!(wire.starts_with(r#"[{"id":"m003","at":3"#));
    assert!(wire.contains(r#""id":"m202","at":202"#));
    assert!(wire.contains(r#""text":"Message \ud800""#));
    assert!(wire.contains(r#""humanId":"guest","access":"limited""#));
    assert!(!wire.contains("internal"));
}

fn change(text: &str, txn: &str) -> Batch {
    let data = format!(
        r#"{{"id":"post","roomId":"room","at":1.5,"text":"{text}","from":{{"name":"Owner"}}}}"#
    );
    Batch {
        rooms: vec![RoomRecord {
            id: "room".into(),
            data: format!(r#"{{"id":"room","name":"{text}"}}"#),
        }],
        messages: vec![MessageRecord {
            room_id: "room".into(),
            id: "post".into(),
            at: 1.5,
            data,
            index: Some(IndexText {
                text: text.into(),
                sender: "Owner".into(),
            }),
        }],
        deleted_rooms: vec![],
        txn: Some(txn.into()),
    }
}

#[test]
fn a_failed_receipt_rolls_back_room_message_and_fts_edits() {
    let fixture = Fixture::new();
    let file = fixture.0.join("chat.db");
    let mut store = Store::open(&file).unwrap();
    let room = ["room".to_owned()];
    let initial = change("durable", "transaction");
    store.commit(&initial).unwrap();

    assert!(store.commit(&change("lost", "transaction")).is_err());
    drop(store);
    let store = Store::open(&file).unwrap();
    assert_eq!(
        store.message("room", "post").unwrap().unwrap(),
        initial.messages[0].data
    );
    let surviving = serde_json::to_value(store.rooms(None).unwrap()).unwrap();
    assert_eq!(surviving[0]["data"], initial.rooms[0].data);
    let retained = serde_json::to_value(store.search(&room, "dur", None).unwrap()).unwrap();
    let rolled_back = serde_json::to_value(store.search(&room, "lost", None).unwrap()).unwrap();
    assert_eq!(retained["hits"][0]["at"], 1.5);
    assert!(rolled_back["hits"].as_array().unwrap().is_empty());
    assert_eq!(
        store
            .committed_txns(&["transaction".into(), "other".into()])
            .unwrap(),
        ["transaction"]
    );
}

#[test]
fn the_pinned_writer_refuses_a_replaced_database_before_writing() {
    let fixture = Fixture::new();
    let file = fixture.0.join("chat.db");
    let moved = fixture.0.join("before.db");
    let mut store = Store::open(&file).unwrap();
    let batch = change("durable", "transaction");
    store.commit(&batch).unwrap();
    fs::rename(&file, &moved).unwrap();
    fs::write(&file, "Replacement").unwrap();
    assert!(store.commit(&change("foreign", "other")).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "Replacement");
}

#[test]
fn failed_second_week_voids_earlier_appends_without_creating_a_receipt() {
    let f = Fixture::new();
    let root = f.0.join("archive");
    let archive = Archive::new(root.clone());
    let mut store = Store::open(&f.0.join("chat.db")).unwrap();
    let blocked = root.join("2026-W41.jsonl");
    fs::create_dir_all(&blocked).unwrap();
    let mut batch = change("lost", "ignored");
    batch.rooms.push(RoomRecord {
        id: "second".into(),
        data: r#"{"id":"second"}"#.into(),
    });
    let plan: JournalPlan = serde_json::from_str(
        r#"{
        "at":14,"defaultWeek":"2026-W42","rooms":[
            {"id":"room","week":"2026-W40","name":[]},
            {"id":"second","week":"2026-W41","name":[]}
        ]
    }"#,
    )
    .unwrap();
    let outcome = store.commit_journaled(&archive, &batch, &plan).unwrap();
    assert!(matches!(outcome, JournalOutcome::Rejected { .. }));
    assert_eq!(store.counts().unwrap().rooms, 0);
    assert_eq!(store.counts().unwrap().messages, 0);
    fs::remove_dir(blocked).unwrap();
    let outcome: serde_json::Value =
        serde_json::from_str(&audit_json(&root, true, false).unwrap()).unwrap();
    let lines = outcome["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines.last().unwrap()["kind"], "void");
    assert!(lines.iter().all(|line| line["txn"] == lines[0]["txn"]));
    let id = lines[0]["txn"].as_str().unwrap().to_owned();
    assert!(store.committed_txns(&[id]).unwrap().is_empty());
    assert_eq!(
        audit_json(&root, true, true).unwrap(),
        r#"{"torn":0,"lines":[]}"#
    );
}

#[test]
fn live_journal_preserves_json_stringify_bytes_and_shares_the_database_receipt() {
    let f = Fixture::new();
    let root = f.0.join("archive");
    let archive = Archive::new(root.clone());
    let mut store = Store::open(&f.0.join("chat.db")).unwrap();
    let mut batch = change("voice", "ignored");
    batch.rooms[0].data = r#"{"id":"room","name":"Voice\ud800🦀"}"#.into();
    batch.messages[0].data =
        r#"{"id":"post","roomId":"room","at":1.5,"text":"voice\udc00","from":{"name":"Owner \ud800"}}"#.into();
    batch.messages[0].index.as_mut().unwrap().sender = "Owner �".into();
    let plan: JournalPlan = serde_json::from_str(
        r#"{
        "at":1.25,"defaultWeek":"2026-W40","rooms":[
            {"id":"room","week":"2026-W40","name":[86,111,105,99,101,55296,55358,56704]}
        ]
    }"#,
    )
    .unwrap();
    assert!(matches!(
        store.commit_journaled(&archive, &batch, &plan).unwrap(),
        JournalOutcome::Committed
    ));
    let txn: String = store
        .db
        .query_row("SELECT id FROM txns", [], |row| row.get(0))
        .unwrap();
    let expected = format!(
        concat!(
            r#"{{"kind":"room","txn":"{}","roomId":"room","archivedAt":1.25,"data":{{"id":"room","name":"Voice\ud800🦀"}}}}"#,
            "\n",
            r#"{{"txn":"{}","roomId":"room","room":"Voice\ud800🦀","archivedAt":1.25,"message":{{"id":"post","roomId":"room","at":1.5,"text":"voice\udc00","from":{{"name":"Owner \ud800"}}}}}}"#,
            "\n",
        ),
        txn, txn,
    );
    assert_eq!(
        fs::read_to_string(root.join("2026-W40.jsonl")).unwrap(),
        expected
    );
    let search =
        serde_json::to_value(store.search(&["room".into()], "voice", None).unwrap()).unwrap();
    assert_eq!(search["hits"][0]["sender"], "Owner �");
}

#[test]
fn trimming_keeps_durable_history_and_removals_work_on_a_scoped_sync() {
    let f = Fixture::new();
    let mut store = Store::open(&f.0.join("chat.db")).unwrap();
    let live = ["first".into(), "second".into()];
    let input = WindowInput {
        live: &live,
        limit: 1,
        selected: vec![
            WindowRoom {
                id: "first",
                data: r#"{"id":"first"}"#,
                week: None,
                visible: None,
                messages: vec![
                    WindowMessage {
                        id: "old",
                        data: r#"{"id":"old","at":1}"#,
                    },
                    WindowMessage {
                        id: "recent",
                        data: r#"{"id":"recent","at":2}"#,
                    },
                ],
            },
            WindowRoom {
                id: "second",
                data: r#"{"id":"second"}"#,
                week: None,
                visible: None,
                messages: vec![],
            },
        ],
    };
    let result = serde_json::to_value(store.sync_window(input, None).unwrap()).unwrap();
    assert_eq!(
        result["trimmed"],
        serde_json::json!([{"id":"first","count":1}])
    );
    assert_eq!(
        store.committed_window()[0].messages,
        [r#"{"id":"recent","at":2}"#]
    );
    assert!(store.message("first", "old").unwrap().is_some());

    let visible = ["recent".into(), "next".into()];
    let scoped = WindowInput {
        live: &live[..1],
        limit: 1,
        selected: vec![WindowRoom {
            id: "first",
            data: r#"{"id":"first"}"#,
            week: None,
            visible: Some(&visible),
            messages: vec![WindowMessage {
                id: "next",
                data: r#"{"id":"next","at":3}"#,
            }],
        }],
    };
    store.sync_window(scoped, None).unwrap();
    assert_eq!(store.committed_window().len(), 1);
    assert_eq!(
        store.committed_window()[0].messages,
        [r#"{"id":"next","at":3}"#]
    );
    assert_eq!(store.rooms(None).unwrap()[0].messages.len(), 3);
}

#[test]
fn failed_journal_commit_keeps_the_entire_previous_window() {
    let f = Fixture::new();
    let mut store = Store::open(&f.0.join("chat.db")).unwrap();
    let live = ["room".into()];
    const OLD: WindowMessage<'static> = WindowMessage {
        id: "old",
        data: r#"{"id":"old","at":1}"#,
    };
    let proposal = |data, messages| WindowInput {
        live: &live,
        limit: 1,
        selected: vec![WindowRoom {
            id: "room",
            data,
            week: None,
            messages,
            visible: None,
        }],
    };
    let initial = proposal(r#"{"id":"room","name":"before"}"#, vec![OLD]);
    store.sync_window(initial, None).unwrap();
    store.db.execute_batch(
        "CREATE TRIGGER reject BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    ).unwrap();
    let edited = proposal(
        r#"{"id":"room","name":"after"}"#,
        vec![
            OLD,
            WindowMessage {
                id: "lost",
                data: r#"{"id":"lost","at":2}"#,
            },
        ],
    );
    let archive = Archive::new(f.0.join("archive"));
    let journal = Journal {
        archive: &archive,
        at: 3.0,
        default_week: "2026-W40".into(),
    };
    let failed = serde_json::to_value(store.sync_window(edited, Some(journal)).unwrap()).unwrap();
    assert_eq!(failed["status"], "rejected");
    assert_eq!(failed["trimmed"], serde_json::json!([]));
    let rooms = store.committed_window();
    assert_eq!(rooms[0].data, r#"{"id":"room","name":"before"}"#);
    assert_eq!(rooms[0].messages, [r#"{"id":"old","at":1}"#]);
    assert!(store.message("room", "lost").unwrap().is_none());
}
