use super::{Fixture, Store};
use crate::{
    chat_archive::read_files,
    chat_database::office_rooms::{LiveChat, RoomChange, RoomManaged, RoomsOrdered},
    chat_journal::unvoided_transactions,
};
use serde_json::{Value, json};

mod read;

const AT: i64 = 1_767_578_800_000;
const ROOM: &str = r#"{"id":"room","name":"Office","createdAt":1,"userReadAt":1,"members":[{"sessionId":"lead","role":"coordinator"}]}"#;

fn seeded(rows: &[(&str, &str)]) -> (Fixture, Store) {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    for row in rows {
        store
            .db
            .execute("INSERT INTO rooms VALUES (?1, ?2)", [row.0, row.1])
            .unwrap();
    }
    (fixture, store)
}

fn stored(store: &Store, id: &str) -> String {
    store
        .db
        .query_row("SELECT data FROM rooms WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
}

fn change(chat: &mut LiveChat, id: &str, change: RoomChange) -> RoomManaged {
    chat.change_room(id, &change, AT, |_| Some(()), |_, ()| true)
        .unwrap()
}

fn saved(outcome: RoomManaged) -> Value {
    match outcome {
        RoomManaged::Saved(view) => serde_json::from_str(view.get()).unwrap(),
        _ => panic!("the room change was not saved"),
    }
}

fn refusal(outcome: RoomManaged) -> (String, String) {
    match outcome {
        RoomManaged::Refused { code, message } => (code, message),
        _ => panic!("the room change was not refused"),
    }
}

fn edit(name: Option<&str>, topic: Option<&str>) -> RoomChange {
    RoomChange::Edit {
        name: name.map(str::to_owned),
        topic: topic.map(str::to_owned),
    }
}

#[test]
fn room_settings_keep_the_console_record_layout_through_each_change() {
    let (fixture, store) = seeded(&[("room", ROOM)]);
    let mut chat = LiveChat::new(fixture.0.clone());
    let view = saved(change(
        &mut chat,
        "room",
        edit(Some("  Plans  "), Some(" Next week ")),
    ));
    assert_eq!(
        view,
        json!({
            "id":"room", "name":"Plans", "createdAt":1, "coordinatorId":"lead",
            "topic":"Next week", "visibility":"private", "userReadAt":1,
        })
    );
    let tail = r#""userReadAt":1,"members":[{"sessionId":"lead","role":"coordinator"}]"#;
    assert_eq!(
        stored(&store, "room"),
        format!(r#"{{"id":"room","name":"Plans","createdAt":1,{tail},"topic":"Next week"}}"#)
    );
    let placed = RoomChange::Place {
        workspace: Some("Lab".into()),
        category: Some(String::new()),
    };
    assert_eq!(saved(change(&mut chat, "room", placed))["workspace"], "Lab");
    saved(change(&mut chat, "room", edit(None, Some(""))));
    assert_eq!(
        stored(&store, "room"),
        format!(r#"{{"id":"room","name":"Plans","createdAt":1,{tail},"workspace":"Lab"}}"#)
    );
    let archived = saved(change(&mut chat, "room", RoomChange::Archive(true)));
    assert_eq!(archived["archivedAt"], AT);
    // A second archive keeps the first time, and restoring removes the field.
    assert_eq!(
        chat.change_room(
            "room",
            &RoomChange::Archive(true),
            AT + 5,
            |_| Some(()),
            |_, ()| true
        )
        .map(saved)
        .unwrap()["archivedAt"],
        AT
    );
    let restored = saved(change(&mut chat, "room", RoomChange::Archive(false)));
    assert!(restored.get("archivedAt").is_none());
    assert_eq!(
        stored(&store, "room"),
        format!(r#"{{"id":"room","name":"Plans","createdAt":1,{tail},"workspace":"Lab"}}"#)
    );
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert_eq!(unvoided_transactions(journal).unwrap().len(), 5);
}

#[test]
fn a_room_setting_is_voided_when_the_record_or_authority_changes_before_commit() {
    let (fixture, store) = seeded(&[("room", ROOM)]);
    let mut chat = LiveChat::new(fixture.0.clone());
    let moved = ROOM.replace("Office", "Moved");
    let raced = chat
        .change_room(
            "room",
            &edit(Some("Plans"), None),
            AT,
            |_| {
                store
                    .db
                    .execute("UPDATE rooms SET data = ?1 WHERE id = 'room'", [&moved])
                    .unwrap();
                Some(())
            },
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(raced, RoomManaged::Changed));
    // A change that alters nothing needs the same current authority as one that commits.
    for requested in [RoomChange::Archive(true), edit(Some("Moved"), None)] {
        let unadmitted = chat.change_room("room", &requested, AT, |_| None::<()>, |_, ()| true);
        assert!(unadmitted.is_err());
        let stale = chat
            .change_room("room", &requested, AT, |_| Some(()), |_, ()| false)
            .unwrap();
        assert!(matches!(stale, RoomManaged::Changed));
    }
    assert_eq!(stored(&store, "room"), moved);
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert!(unvoided_transactions(journal).unwrap().is_empty());
}

#[test]
fn direct_and_foreign_rooms_refuse_channel_settings_with_the_console_wording() {
    let pair = r#"{"id":"dm","name":"","createdAt":2,"kind":"dm","dm":["employee","user"],"members":[{"sessionId":"employee"}]}"#;
    let foreign = r#"{"id":"theirs","name":"Theirs","createdAt":3,"owner":"other"}"#;
    let (fixture, store) = seeded(&[("room", ROOM), ("dm", pair), ("theirs", foreign)]);
    let mut chat = LiveChat::new(fixture.0.clone());
    for (requested, code, message) in [
        (
            RoomChange::Archive(true),
            "CONFLICT",
            "A direct message cannot be archived",
        ),
        (
            edit(Some("Renamed"), None),
            "CONFLICT",
            "A two-person direct message cannot be renamed",
        ),
        (
            edit(None, Some("Topic")),
            "INVALID_INPUT",
            "A direct message has no topic",
        ),
        (
            RoomChange::Place {
                workspace: Some("Lab".into()),
                category: None,
            },
            "CONFLICT",
            "A direct message has no workspace or category",
        ),
    ] {
        assert_eq!(
            refusal(change(&mut chat, "dm", requested)),
            (code.to_owned(), message.to_owned())
        );
    }
    for id in ["theirs", "missing"] {
        assert!(matches!(
            change(&mut chat, id, RoomChange::Archive(true)),
            RoomManaged::Missing
        ));
    }
    assert_eq!(stored(&store, "dm"), pair);
    assert_eq!(stored(&store, "theirs"), foreign);
    assert!(!fixture.0.join("chat-archive").exists());
}

#[test]
fn a_new_channel_is_stored_as_the_console_writes_it_and_counts_against_the_limit() {
    use crate::chat_database::office_rooms::list;

    let fixture = Fixture::new();
    let mut chat = LiveChat::new(fixture.0.clone());
    assert!(
        chat.create_room("Plans", AT, |_| None::<()>, |_, ()| true)
            .is_err()
    );
    assert!(!fixture.0.join("chat.db").exists());
    let create = |chat: &mut LiveChat, name: &str| {
        chat.create_room(name, AT, |_| Some(()), |_, ()| true)
            .unwrap()
    };
    let view = saved(create(&mut chat, "  Plans  "));
    let id = view["id"].as_str().unwrap().to_owned();
    assert_eq!(
        view,
        json!({"id":id,"name":"Plans","createdAt":AT,"visibility":"private","userReadAt":AT})
    );
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    assert_eq!(
        stored(&store, &id),
        format!(
            r#"{{"id":"{id}","name":"Plans","createdAt":{AT},"userReadAt":{AT},"members":[]}}"#
        )
    );
    assert_eq!(
        refusal(create(&mut chat, "   ")),
        (
            "INVALID_INPUT".to_owned(),
            "A chatroom needs a name".to_owned()
        )
    );
    let stale = chat
        .create_room("Stale", AT, |_| Some(()), |_, ()| false)
        .unwrap();
    assert!(matches!(stale, RoomManaged::Changed));
    for index in 1..50 {
        let row = format!(r#"{{"id":"r{index}","name":"Room","createdAt":{index}}}"#);
        store
            .db
            .execute(
                "INSERT INTO rooms VALUES (?1, ?2)",
                [format!("r{index}"), row],
            )
            .unwrap();
    }
    assert_eq!(
        refusal(create(&mut chat, "One too many")),
        ("CONFLICT".to_owned(), "At most 50 chatrooms".to_owned())
    );
    assert_eq!(list(&fixture.0).unwrap().len(), 50);
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert_eq!(unvoided_transactions(journal).unwrap().len(), 1);
}

#[test]
fn a_sidebar_order_positions_only_this_offices_channels_in_one_transaction() {
    let pair = r#"{"id":"dm","name":"","createdAt":2,"kind":"dm","dm":["employee","user"]}"#;
    let (fixture, store) = seeded(&[
        ("a", r#"{"id":"a","name":"A","createdAt":1,"position":1}"#),
        ("b", r#"{"id":"b","name":"B","createdAt":2,"position":7}"#),
        ("c", r#"{"id":"c","name":"C","createdAt":3,"members":[]}"#),
        ("dm", pair),
        (
            "theirs",
            r#"{"id":"theirs","name":"T","createdAt":4,"owner":"other"}"#,
        ),
    ]);
    let mut chat = LiveChat::new(fixture.0.clone());
    let ids = ["c", "dm", "missing", "a", "c", "theirs"].map(str::to_owned);
    let stale = chat
        .order_rooms(&ids, AT, |_| Some(()), |_, ()| false)
        .unwrap();
    assert!(matches!(stale, RoomsOrdered::Changed));
    assert_eq!(
        stored(&store, "a"),
        r#"{"id":"a","name":"A","createdAt":1,"position":1}"#
    );
    for _ in 0..2 {
        let placed = chat
            .order_rooms(&ids, AT, |_| Some(()), |_, ()| true)
            .unwrap();
        assert!(matches!(placed, RoomsOrdered::Placed(2)));
    }
    assert_eq!(
        stored(&store, "a"),
        r#"{"id":"a","name":"A","createdAt":1,"position":2}"#
    );
    assert_eq!(
        stored(&store, "b"),
        r#"{"id":"b","name":"B","createdAt":2,"position":7}"#
    );
    assert_eq!(
        stored(&store, "c"),
        r#"{"id":"c","name":"C","createdAt":3,"members":[],"position":1}"#
    );
    assert_eq!(stored(&store, "dm"), pair);
    assert!(!stored(&store, "theirs").contains("position"));
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert_eq!(unvoided_transactions(journal).unwrap().len(), 1);
}

fn messages(store: &Store, room: &str) -> Vec<Value> {
    let mut rows = store
        .db
        .prepare("SELECT data FROM messages WHERE room_id = ?1 ORDER BY at")
        .unwrap();
    rows.query_map([room], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|data| serde_json::from_str(&data.unwrap()).unwrap())
        .collect()
}

fn visibility(public: bool) -> RoomChange {
    RoomChange::Visibility {
        public,
        by: "Owner".encode_utf16().collect(),
    }
}

#[test]
fn a_visibility_change_is_audited_and_announced_only_when_it_commits() {
    let pair = r#"{"id":"dm","name":"","createdAt":2,"kind":"dm","dm":["employee","user"],"members":[{"sessionId":"employee"}]}"#;
    let (fixture, store) = seeded(&[("room", ROOM), ("dm", pair)]);
    let later = AT + 5;
    let earlier = json!({
        "id":"earlier", "roomId":"room", "at":later, "text":"Ahead of the clock",
        "from":{"kind":"agent","name":"Lead","sessionId":"lead"},
    });
    store
        .db
        .execute(
            "INSERT INTO messages VALUES ('room', 'earlier', ?1, ?2)",
            rusqlite::params![later, earlier.to_string()],
        )
        .unwrap();
    let mut chat = LiveChat::new(fixture.0.clone());
    let audit = fixture.0.join("chatrooms.json.audit.jsonl");
    let stale = chat
        .change_room("room", &visibility(true), AT, |_| Some(()), |_, ()| false)
        .unwrap();
    assert!(matches!(stale, RoomManaged::Changed));
    assert_eq!(
        refusal(change(&mut chat, "dm", visibility(true))),
        (
            "CONFLICT".to_owned(),
            "A direct message is always private".to_owned()
        )
    );
    // Setting what a channel already is changes and records nothing.
    assert_eq!(
        saved(change(&mut chat, "room", visibility(false)))["visibility"],
        "private"
    );
    assert!(!audit.exists());
    assert_eq!(stored(&store, "room"), ROOM);
    assert_eq!(messages(&store, "room").len(), 1);

    for _ in 0..2 {
        let view = saved(change(&mut chat, "room", visibility(true)));
        assert_eq!(view["visibility"], "public");
    }
    assert_eq!(
        stored(&store, "room"),
        format!(
            r#"{},"visibility":"public"}}"#,
            ROOM.strip_suffix('}').unwrap()
        )
    );
    assert_eq!(
        saved(change(&mut chat, "room", visibility(false)))["visibility"],
        "private"
    );
    assert_eq!(stored(&store, "room"), ROOM);
    let lines = messages(&store, "room");
    assert_eq!(lines.len(), 3);
    for (line, at, words) in [
        (&lines[1], later + 1, "public"),
        (&lines[2], later + 2, "private"),
    ] {
        assert_eq!(line["from"], json!({"kind":"system","name":"system"}));
        assert_eq!(line["to"], "all");
        assert_eq!(line["at"], at);
        assert_eq!(line["text"], format!("The owner made this channel {words}"));
    }
    assert_eq!(
        std::fs::read_to_string(audit).unwrap(),
        format!(
            concat!(
                r#"{{"at":{at},"action":"visibility","roomId":"room","by":"Owner","byKind":"user","from":"private","to":"public"}}"#,
                "\n",
                r#"{{"at":{at},"action":"visibility","roomId":"room","by":"Owner","byKind":"user","from":"public","to":"private"}}"#,
                "\n",
            ),
            at = AT
        )
    );
}

#[test]
fn a_member_notification_choice_edits_only_that_seat() {
    let seats = r#"{"id":"room","name":"Office","createdAt":1,"members":[{"sessionId":"lead","role":"coordinator","goal":""},{"sessionId":"agent","role":"agent","goal":"Review"}]}"#;
    let bare = r#"{"id":"bare","name":"Bare","createdAt":2}"#;
    let (fixture, store) = seeded(&[("room", seats), ("bare", bare)]);
    let mut chat = LiveChat::new(fixture.0.clone());
    let notify = |member: &str, mentions| RoomChange::Notify {
        member: member.to_owned(),
        mentions,
    };
    assert_eq!(
        saved(change(&mut chat, "room", notify("agent", true))),
        json!({"member":{"sessionId":"agent","role":"agent","goal":"Review","notify":"mentions"}})
    );
    assert_eq!(
        stored(&store, "room"),
        seats.replace(
            r#""goal":"Review""#,
            r#""goal":"Review","notify":"mentions""#
        )
    );
    assert_eq!(
        saved(change(&mut chat, "room", notify("agent", false))),
        json!({"member":{"sessionId":"agent","role":"agent","goal":"Review"}})
    );
    assert_eq!(stored(&store, "room"), seats);
    for room in ["room", "bare"] {
        assert_eq!(
            refusal(change(&mut chat, room, notify("stranger", true))),
            ("NOT_FOUND".to_owned(), "No such member".to_owned())
        );
    }
    assert_eq!(stored(&store, "bare"), bare);
    let journal = read_files(&fixture.0.join("chat-archive"), true).unwrap();
    assert_eq!(unvoided_transactions(journal).unwrap().len(), 2);
}
