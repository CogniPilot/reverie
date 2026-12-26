use super::{Fixture, Store};
use crate::chat_database::office_rooms::{Audience, attachment_references, room_present};
use serde_json::json;

fn seed(fixture: &Fixture) {
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    for room in [
        json!({"id":"room","name":"Office","createdAt":1}),
        json!({"id":"dm","name":"","createdAt":2,"kind":"dm","dm":["user","employee"],"members":[{"sessionId":"employee"}]}),
        json!({"id":"agents","name":"","createdAt":3,"kind":"dm","dm":["employee","other"],"members":[]}),
        json!({"id":"archived","name":"Old","createdAt":4,"archivedAt":9}),
    ] {
        store
            .db
            .execute(
                "INSERT INTO rooms VALUES (?1, ?2)",
                [room["id"].as_str().unwrap(), &room.to_string()],
            )
            .unwrap();
    }
    let from = json!({"kind":"user","name":"Owner"});
    let file = |id: &str| json!({"id":id,"name":"n","size":1,"type":"t","path":"/p"});
    for (room, id, extra) in [
        ("room", "plain", json!({})),
        (
            "room",
            "live",
            json!({"attachments":[file("live"), file("both"), file("twice")]}),
        ),
        (
            "room",
            "deleted",
            json!({"deleted":{"at":5,"by":"Owner","attachments":[file("dead"), file("both")]}}),
        ),
        (
            "room",
            "kept",
            json!({"deleted":{"at":5,"by":"Owner"},"attachments":[file("orphaned"), file("twice")]}),
        ),
        (
            "room",
            "odd",
            json!({"attachments":[{"name":"no id"}, {"id":7}, "text"],"deleted":false}),
        ),
        (
            "room",
            "words",
            json!({"text":"the word \"attachments\" alone names nothing"}),
        ),
        ("dm", "direct", json!({"attachments":[file("direct")]})),
        ("archived", "old", json!({"attachments":[file("old")]})),
    ] {
        let mut message = json!({"id":id,"roomId":room,"at":4,"text":"","from":from});
        message
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        store
            .db
            .execute(
                "INSERT INTO messages VALUES (?1, ?2, 4, ?3)",
                [room, id, &message.to_string()],
            )
            .unwrap();
    }
}

#[test]
fn a_room_keeps_every_named_upload_and_serves_all_but_the_ones_only_a_deleted_message_names() {
    let fixture = Fixture::new();
    seed(&fixture);
    let references = attachment_references(&fixture.0, "room", Audience::PrimaryOwner)
        .unwrap()
        .unwrap();
    let mut kept = references
        .kept()
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    kept.sort_unstable();
    assert_eq!(kept, ["both", "dead", "live", "orphaned", "twice"]);
    for (file, served) in [
        ("live", true),
        ("both", true),
        ("twice", true),
        ("dead", false),
        // Named only by a deleted message that kept its list: held for a restore, and not hidden by a tombstone.
        ("orphaned", true),
        ("never-posted", true),
    ] {
        assert_eq!(references.serves(file), served, "{file}");
    }
    let direct = attachment_references(&fixture.0, "dm", Audience::PrimaryOwner)
        .unwrap()
        .unwrap();
    assert!(direct.kept().contains("direct"));
}

#[test]
fn rooms_outside_the_audience_have_no_references() {
    let fixture = Fixture::new();
    seed(&fixture);
    for (room, audience, present) in [
        ("room", Audience::PrimaryOwner, true),
        ("room", Audience::Shared, true),
        ("dm", Audience::PrimaryOwner, true),
        ("dm", Audience::Shared, false),
        ("agents", Audience::PrimaryOwner, false),
        ("archived", Audience::PrimaryOwner, false),
        ("missing", Audience::PrimaryOwner, false),
    ] {
        assert_eq!(
            room_present(&fixture.0, room, audience).unwrap(),
            present,
            "{room}"
        );
        assert_eq!(
            attachment_references(&fixture.0, room, audience)
                .unwrap()
                .is_some(),
            present,
            "{room}"
        );
    }
    let empty = Fixture::new();
    assert!(!room_present(&empty.0, "room", Audience::PrimaryOwner).unwrap());
    assert!(
        attachment_references(&empty.0, "room", Audience::PrimaryOwner)
            .unwrap()
            .is_none()
    );
}
