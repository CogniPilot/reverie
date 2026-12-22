use super::*;
use crate::chat_database::office_rooms::{EmployeeDraft, EmployeePost, LiveChat};
use std::cell::Cell;

const FIRST: &str = "11111111-9999-4999-8999-111111111111";
const SECOND: &str = "22222222-9999-4999-8999-222222222222";
const PEER: &str = "33333333-9999-4999-8999-333333333333";

fn draft(value: Json) -> EmployeeDraft {
    let parsed: EmployeeDraft = serde_json::from_value(value).unwrap();
    assert!(parsed.valid());
    parsed
}

#[test]
fn employee_text_posts_keep_durable_attribution_replies_and_distinct_crossing_results() {
    let fixture = Fixture::new();
    let db = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&db, "work", json!({}));
    room(
        &db,
        "private",
        json!({"members":[{"sessionId":"another-session"}]}),
    );
    for (id, at) in [(FIRST, 3.), (SECOND, 4.)] {
        message(&db, "work", id, at, json!({}));
    }
    message(&db, "private", PEER, 7., json!({}));

    let mut writer = LiveChat::new(fixture.0.clone());
    let post = |writer: &mut LiveChat, value| {
        writer
            .append_employee("work", &caller(), draft(value), 10, || true)
            .unwrap()
    };
    let absent = post(&mut writer, json!({"text":"try","ifLatest":true}));
    assert!(
        matches!(absent, EmployeePost::Crossed(wire) if wire.get().contains("CHAT_NO_READ_MARK"))
    );
    let crossed = post(&mut writer, json!({"text":"try","ifNoNewerThan":FIRST}));
    assert!(matches!(crossed, EmployeePost::Crossed(wire) if wire.get().contains(SECOND)));
    let foreign = post(&mut writer, json!({"text":"try","replyTo":PEER}));
    assert!(matches!(foreign, EmployeePost::Invalid(_)));

    fixture.document(
        "chat-last-seen.json",
        json!({SEAT:{"work":{"at":4,"messageId":SECOND}}}),
    );
    let saved = post(
        &mut writer,
        json!({"text":"Answer both requests", "replyTo":SECOND,
        "alsoAnswers":[FIRST],"ifLatest":true,"to":["ignored"]}),
    );
    let EmployeePost::Saved(wire) = saved else {
        panic!("expected committed post");
    };
    let posted: Json = serde_json::from_str(wire.get()).unwrap();
    let message = &posted["message"];
    assert_eq!(message["from"]["kind"], "agent");
    assert_eq!(message["from"]["sessionId"], SEAT);
    assert_eq!(message["from"]["employeeId"], EMPLOYEE);
    assert_eq!(message["to"], "all");
    assert_eq!(message["replyTo"], SECOND);
    assert_eq!(message["alsoAnswers"][0], FIRST);
    assert_eq!(posted["toIgnored"], true);
    let id = message["id"].as_str().unwrap();
    let reopened = Store::open(&fixture.0.join("chat.db")).unwrap();
    let raw: String = reopened
        .db
        .query_row(
            "SELECT data FROM messages WHERE room_id='work' AND id=?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Json>(&raw).unwrap(), *message);
    assert!(
        reopened
            .db
            .query_row("SELECT COUNT(*) FROM txns", [], |row| row.get::<_, i64>(0))
            .unwrap()
            >= 1
    );
}

#[test]
fn role_and_membership_authority_fence_employee_posts() {
    let fixture = Fixture::new();
    let db = Store::open(&fixture.0.join("chat.db")).unwrap();
    let override_entry = json!({"target":{"kind":"member","id":SEAT},"deny":["messages.post"],
        "allow":[],"setByRank":40});
    room(&db, "bounded", json!({"overrides":[override_entry]}));
    room(&db, "foreign", json!({"owner":"different-company"}));
    let mut writer = LiveChat::new(fixture.0.clone());
    let input = || draft(json!({"text":"A bounded write"}));
    assert!(matches!(
        writer
            .append_employee("foreign", &caller(), input(), 11, || true)
            .unwrap(),
        EmployeePost::Missing
    ));
    assert!(matches!(
        writer
            .append_employee("bounded", &caller(), input(), 11, || true)
            .unwrap(),
        EmployeePost::Forbidden
    ));
    let roles = |role: &str| json!({"version":1,"roles":[],"assignments":[{"employeeId":EMPLOYEE,"roleId":role}]});
    fixture.document("roles.json", roles("moderator"));
    let checks = Cell::new(0);
    assert!(matches!(
        writer
            .append_employee("bounded", &caller(), input(), 11, || {
                checks.set(checks.get() + 1);
                if checks.get() == 2 {
                    fixture.document("roles.json", roles("member"));
                }
                true
            })
            .unwrap(),
        EmployeePost::Refused
    ));
    assert_eq!(checks.get(), 2);
    let count: i64 = db
        .db
        .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn crossing_rechecks_restored_messages_even_when_the_room_tail_is_unchanged() {
    let fixture = Fixture::new();
    let db = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&db, "work", json!({}));
    message(&db, "work", FIRST, 3., json!({}));
    message(&db, "work", SECOND, 4., json!({"deleted":{"at":5}}));
    let mut writer = LiveChat::new(fixture.0.clone());
    let calls = Cell::new(0);
    let post = writer
        .append_employee(
            "work",
            &caller(),
            draft(json!({"text":"reply","ifNoNewerThan":FIRST})),
            12,
            || {
                if calls.get() == 0 {
                    db.db
                        .execute(
                            "UPDATE messages SET data=json_remove(data, '$.deleted') WHERE id=?1",
                            [SECOND],
                        )
                        .unwrap();
                }
                calls.set(calls.get() + 1);
                true
            },
        )
        .unwrap();
    assert!(matches!(post, EmployeePost::Refused));
    assert_eq!(calls.get(), 2);
    let count: i64 = db
        .db
        .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 2);
}
