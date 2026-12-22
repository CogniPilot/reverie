use super::{Fixture, Store};
use crate::chat_database::office_rooms::{Change, Edit, EditRequest, LiveChat};
use std::fs;

const AT: i64 = 1_767_578_800_000;

fn room(store: &Store) {
    let room = serde_json::json!({
        "id":"room", "name":"Office", "createdAt":1,
        "members":[{"sessionId":"agent-1","lastName":"Rex"}],
    });
    store
        .db
        .execute("INSERT INTO rooms VALUES ('room', ?1)", [room.to_string()])
        .unwrap();
}

fn insert(store: &Store, id: &str, from: serde_json::Value, text: &str) {
    let message = serde_json::json!({
        "id":id, "roomId":"room", "at":10, "text":text, "to":"all", "from":from,
    });
    store
        .db
        .execute(
            "INSERT INTO messages VALUES ('room', ?1, 10, ?2)",
            rusqlite::params![id, message.to_string()],
        )
        .unwrap();
}

fn owner() -> serde_json::Value {
    serde_json::json!({"kind":"user","name":"Owner"})
}

fn agent() -> serde_json::Value {
    serde_json::json!({"kind":"agent","name":"Rex","sessionId":"agent-1"})
}

fn stored(store: &Store, id: &str) -> serde_json::Value {
    let raw: String = store
        .db
        .query_row(
            "SELECT data FROM messages WHERE room_id = 'room' AND id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn request<'a>(message: &'a str, text: &'a str) -> EditRequest<'a> {
    change(message, Change::Edit { text })
}

fn change<'a>(message: &'a str, change: Change<'a>) -> EditRequest<'a> {
    EditRequest {
        room: "room",
        message,
        change,
        by: "Owner",
        at: AT,
    }
}

fn audit_lines(fixture: &Fixture) -> Vec<serde_json::Value> {
    fs::read_to_string(fixture.0.join("chatrooms.json.audit.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn an_owner_edit_audits_the_original_saves_the_new_text_and_requeues_its_recipients() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    insert(&store, "m1", owner(), "deploy X tonight");
    let outcome = LiveChat::new(fixture.0.clone())
        .change_message(
            &request("m1", "actually, do not deploy X"),
            |_| Some(()),
            |_, ()| true,
        )
        .unwrap();
    let Edit::Saved(saved) = outcome else {
        panic!("the edit was not saved");
    };
    let saved: serde_json::Value = serde_json::from_str(saved.get()).unwrap();
    assert_eq!(saved["text"], "actually, do not deploy X");
    assert!(saved["edited"].is_object());
    assert_eq!(stored(&store, "m1"), saved);
    let audit = audit_lines(&fixture);
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["action"], "edit");
    assert_eq!(audit[0]["messageId"], "m1");
    assert_eq!(audit[0]["before"], "deploy X tonight");
    assert_eq!(audit[0]["after"], "actually, do not deploy X");
    let (pending, _) = crate::chat_pending_delivery::Store::open(
        &fixture.0.join("chat-pending-delivery.db"),
        false,
    )
    .unwrap();
    let receipts = pending.list().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].session_id, "agent-1");
    assert_eq!(receipts[0].message_id, "m1");
}

#[test]
fn an_agents_message_is_refused_and_left_as_it_was() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    insert(&store, "m1", agent(), "status: green");
    let before = stored(&store, "m1");
    let outcome = LiveChat::new(fixture.0.clone())
        .change_message(&request("m1", "status: red"), |_| Some(()), |_, ()| true)
        .unwrap();
    assert!(matches!(outcome, Edit::Rejected { ref code, .. } if !code.is_empty()));
    assert_eq!(stored(&store, "m1"), before);
    assert!(audit_lines(&fixture).is_empty());
}

#[test]
fn the_same_text_writes_nothing() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    insert(&store, "m1", owner(), "same");
    let outcome = LiveChat::new(fixture.0.clone())
        .change_message(&request("m1", "  same  "), |_| Some(()), |_, ()| true)
        .unwrap();
    assert!(matches!(outcome, Edit::Unchanged(_)));
    assert!(audit_lines(&fixture).is_empty());
    let missing = LiveChat::new(fixture.0.clone())
        .change_message(&request("absent", "text"), |_| Some(()), |_, ()| true)
        .unwrap();
    assert!(matches!(missing, Edit::Missing));
}

#[test]
fn a_message_changed_during_admission_is_not_overwritten() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    insert(&store, "m1", owner(), "first");
    let outcome = LiveChat::new(fixture.0.clone())
        .change_message(
            &request("m1", "second"),
            |_| {
                store
                    .db
                    .execute(
                        "UPDATE messages SET data = json_set(data, '$.text', 'changed') WHERE id = 'm1'",
                        [],
                    )
                    .unwrap();
                Some(())
            },
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(outcome, Edit::Refused));
    assert_eq!(stored(&store, "m1")["text"], "changed");
}

#[test]
fn a_deletion_keeps_a_tombstone_and_a_restore_brings_the_original_back() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    insert(&store, "m1", agent(), "an agent's message");
    let original = stored(&store, "m1");
    let deleted = LiveChat::new(fixture.0.clone())
        .change_message(
            &change("m1", Change::Delete { rank: 100. }),
            |_| Some(()),
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(deleted, Edit::Saved(_)));
    let tombstone = stored(&store, "m1");
    assert!(tombstone["deleted"].is_object(), "{tombstone}");
    let again = LiveChat::new(fixture.0.clone())
        .change_message(
            &change("m1", Change::Delete { rank: 100. }),
            |_| Some(()),
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(again, Edit::Rejected { ref code, .. } if code == "CONFLICT"));
    let restored = LiveChat::new(fixture.0.clone())
        .change_message(&change("m1", Change::Restore), |_| Some(()), |_, ()| true)
        .unwrap();
    assert!(matches!(restored, Edit::Saved(_)));
    assert_eq!(stored(&store, "m1"), original);
    let actions = audit_lines(&fixture)
        .iter()
        .map(|line| line["action"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(actions, ["delete", "restore"]);
}

#[test]
fn a_pin_is_audited_and_queued_quietly_to_every_member_and_unpinning_reverses_it() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    insert(&store, "m1", owner(), "the plan");
    let pinned = LiveChat::new(fixture.0.clone())
        .change_message(
            &change("m1", Change::Pin { on: true }),
            |_| Some(()),
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(pinned, Edit::Saved(_)));
    assert_eq!(stored(&store, "m1")["pinned"]["kind"], "user");
    let (pending, _) = crate::chat_pending_delivery::Store::open(
        &fixture.0.join("chat-pending-delivery.db"),
        false,
    )
    .unwrap();
    let receipts = pending.list().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].session_id, "agent-1");
    assert!(receipts[0].passive);
    let unpinned = LiveChat::new(fixture.0.clone())
        .change_message(
            &change("m1", Change::Pin { on: false }),
            |_| Some(()),
            |_, ()| true,
        )
        .unwrap();
    assert!(matches!(unpinned, Edit::Saved(_)));
    assert!(stored(&store, "m1").get("pinned").is_none());
    let actions = audit_lines(&fixture)
        .iter()
        .map(|line| line["action"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(actions, ["pin", "unpin"]);
}

#[test]
fn a_direct_conversation_takes_no_pins() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    let dm = serde_json::json!({
        "id":"room", "name":"", "createdAt":1, "kind":"dm", "dm":["user","agent-1"],
        "members":[{"sessionId":"agent-1","lastName":"Rex"}],
    });
    store
        .db
        .execute("INSERT INTO rooms VALUES ('room', ?1)", [dm.to_string()])
        .unwrap();
    insert(&store, "m1", owner(), "hello");
    let outcome = LiveChat::new(fixture.0.clone())
        .change_message(
            &change("m1", Change::Pin { on: true }),
            |_| Some(()),
            |_, ()| true,
        )
        .unwrap();
    assert!(
        matches!(outcome, Edit::Rejected { ref error, .. } if error == "Pins are for channels")
    );
    assert!(stored(&store, "m1").get("pinned").is_none());
}

#[test]
fn closing_a_poll_records_it_once() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    let message = serde_json::json!({
        "id":"p1", "roomId":"room", "at":10, "text":"Ship Friday?", "to":"all",
        "from":{"kind":"agent","name":"Rex","sessionId":"agent-1"},
        "poll":{"question":"Ship Friday?","options":[{"id":"o1","label":"Yes"},{"id":"o2","label":"No"}],"votes":{}},
    });
    store
        .db
        .execute(
            "INSERT INTO messages VALUES ('room', 'p1', 10, ?1)",
            [message.to_string()],
        )
        .unwrap();
    let closed = LiveChat::new(fixture.0.clone())
        .change_message(&change("p1", Change::ClosePoll), |_| Some(()), |_, ()| true)
        .unwrap();
    assert!(matches!(closed, Edit::Saved(_)));
    assert!(stored(&store, "p1")["poll"]["closed"].is_object());
    let (pending, _) = crate::chat_pending_delivery::Store::open(
        &fixture.0.join("chat-pending-delivery.db"),
        false,
    )
    .unwrap();
    let receipts = pending.list().unwrap();
    assert_eq!(
        receipts.len(),
        0,
        "the author's own poll is not offered back to its author"
    );
    let again = LiveChat::new(fixture.0.clone())
        .change_message(&change("p1", Change::ClosePoll), |_| Some(()), |_, ()| true)
        .unwrap();
    assert!(matches!(again, Edit::Rejected { ref code, .. } if code == "CONFLICT"));
    assert_eq!(audit_lines(&fixture)[0]["action"], "poll-close");
}

#[test]
fn a_reaction_toggles_on_and_off_without_an_audit_record() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    insert(&store, "m1", agent(), "done");
    let react = |on| {
        LiveChat::new(fixture.0.clone())
            .change_message(
                &change("m1", Change::React { emoji: "👍", on }),
                |_| Some(()),
                |_, ()| true,
            )
            .unwrap()
    };
    assert!(matches!(react(None), Edit::Saved(_)));
    assert_eq!(
        stored(&store, "m1")["reactions"],
        serde_json::json!({"👍": ["user"]})
    );
    assert!(matches!(react(Some(true)), Edit::Unchanged(_)));
    assert!(matches!(react(None), Edit::Saved(_)));
    assert!(stored(&store, "m1").get("reactions").is_none());
    assert!(!fixture.0.join("chatrooms.json.audit.jsonl").exists());
}

#[test]
fn the_owner_votes_changes_and_withdraws_without_an_audit_record() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store);
    let message = serde_json::json!({
        "id":"p1", "roomId":"room", "at":10, "text":"Ship Friday?", "to":"all",
        "from":{"kind":"agent","name":"Rex","sessionId":"agent-1"},
        "poll":{"question":"Ship Friday?","options":[{"id":"o1","label":"Yes"},{"id":"o2","label":"No"}],"votes":{}},
    });
    store
        .db
        .execute(
            "INSERT INTO messages VALUES ('room', 'p1', 10, ?1)",
            [message.to_string()],
        )
        .unwrap();
    let vote = |options: &[&str]| {
        let options = options
            .iter()
            .map(|option| (*option).to_owned())
            .collect::<Vec<_>>();
        LiveChat::new(fixture.0.clone())
            .change_message(
                &change("p1", Change::Vote { options: &options }),
                |_| Some(()),
                |_, ()| true,
            )
            .unwrap()
    };
    assert!(matches!(vote(&["Yes"]), Edit::Saved(_)));
    assert_eq!(
        stored(&store, "p1")["poll"]["votes"],
        serde_json::json!({"user":["o1"]})
    );
    assert!(matches!(vote(&["o1"]), Edit::Unchanged(_)));
    assert!(matches!(vote(&["2"]), Edit::Saved(_)));
    assert_eq!(
        stored(&store, "p1")["poll"]["votes"],
        serde_json::json!({"user":["o2"]})
    );
    assert!(matches!(vote(&["Maybe"]), Edit::Rejected { .. }));
    assert!(matches!(vote(&[]), Edit::Saved(_)));
    assert_eq!(stored(&store, "p1")["poll"]["votes"], serde_json::json!({}));
    assert!(!fixture.0.join("chatrooms.json.audit.jsonl").exists());
}
