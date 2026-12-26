use super::*;

const SEAT: &str = "0000002d-0035-4000-8000-000000000047";

fn said(store: &Store, room: &str, at: i64, text: &str) {
    let message = json!({
        "id":format!("m{at}"),"roomId":room,"at":at,"text":text,"to":"all",
        "from":{"kind":"agent","sessionId":SEAT,"name":"alpha"},
    });
    store
        .db
        .execute(
            "INSERT INTO messages(room_id,id,at,data) VALUES(?1,?2,?3,?4)",
            rusqlite::params![room, format!("m{at}"), at as f64, message.to_string()],
        )
        .unwrap();
}

fn read(chat: &mut LiveChat, id: &str, at: Option<f64>) -> Value {
    saved(change(chat, id, RoomChange::Read { at }))
}

#[test]
fn a_read_clears_never_moves_backward_and_never_passes_the_newest_message() {
    let (fixture, store) = seeded(&[("room", ROOM)]);
    let mut chat = LiveChat::new(fixture.0.clone());
    said(&store, "room", 10, "one");
    said(&store, "room", 20, "@user two");
    said(&store, "room", 30, "three");
    assert_eq!(
        read(&mut chat, "room", Some(20.)),
        json!({"userReadAt":20,"unread":1,"mentions":0})
    );
    assert!(stored(&store, "room").contains(r#""userReadAt":20,"#));
    // An earlier time leaves the cursor, and the record, as they were.
    let before = stored(&store, "room");
    assert_eq!(read(&mut chat, "room", Some(1.))["userReadAt"], 20);
    assert_eq!(stored(&store, "room"), before);
    assert_eq!(
        read(&mut chat, "room", Some(9_999_999.)),
        json!({"userReadAt":30,"unread":0,"mentions":0})
    );
    // The future was not read ahead: a later message is unread again.
    said(&store, "room", 40, "@owner four");
    assert_eq!(
        read(&mut chat, "room", Some(30.)),
        json!({"userReadAt":30,"unread":1,"mentions":1})
    );
    assert_eq!(
        read(&mut chat, "room", None),
        json!({"userReadAt":40,"unread":0,"mentions":0})
    );
}

#[test]
fn a_read_reaches_the_creation_of_an_empty_room_and_reports_a_missing_one() {
    let empty = r#"{"id":"empty","name":"Empty","createdAt":7,"members":[]}"#;
    let foreign = r#"{"id":"foreign","name":"Other","createdAt":7,"owner":"another","members":[]}"#;
    let (fixture, store) = seeded(&[("empty", empty), ("foreign", foreign)]);
    let mut chat = LiveChat::new(fixture.0.clone());
    assert_eq!(
        read(&mut chat, "empty", None),
        json!({"userReadAt":7,"unread":0,"mentions":0})
    );
    assert!(stored(&store, "empty").contains(r#""userReadAt":7"#));
    for id in ["foreign", "missing"] {
        let outcome = change(&mut chat, id, RoomChange::Read { at: None });
        assert!(matches!(outcome, RoomManaged::Missing));
    }
    assert_eq!(stored(&store, "foreign"), foreign);
}

#[test]
fn a_read_counts_the_owners_conversation_as_mentions_and_one_between_agents_as_nothing() {
    let mine = format!(
        r#"{{"id":"mine","name":"","createdAt":1,"kind":"dm","dm":["user","{SEAT}"],"members":[{{"sessionId":"{SEAT}"}}]}}"#
    );
    let theirs = format!(
        r#"{{"id":"theirs","name":"","createdAt":1,"kind":"dm","dm":["{SEAT}","other"],"members":[{{"sessionId":"{SEAT}"}}]}}"#
    );
    let (fixture, store) = seeded(&[("mine", &mine), ("theirs", &theirs)]);
    let mut chat = LiveChat::new(fixture.0.clone());
    for room in ["mine", "theirs"] {
        said(&store, room, 10, "one");
        said(&store, room, 20, "two");
    }
    assert_eq!(
        read(&mut chat, "mine", Some(10.)),
        json!({"userReadAt":10,"unread":1,"mentions":1})
    );
    assert_eq!(
        read(&mut chat, "theirs", Some(10.)),
        json!({"userReadAt":10,"unread":0,"mentions":0})
    );
}
