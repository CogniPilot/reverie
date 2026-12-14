use super::{Batch, IndexText, MessageRecord, RoomRecord, Store};
use std::{env, fs, path::PathBuf};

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
