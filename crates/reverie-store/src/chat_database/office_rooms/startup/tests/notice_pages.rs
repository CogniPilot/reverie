use super::*;
use crate::chat_database::office_rooms::{
    NoticeAction, NoticeOutcome, NoticeSelection, agent_exact_message, agent_notices,
};
use reverie_contracts::chat_notice::{Cursor, STALE_MIN_AGE_MS};

const NOW: u64 = STALE_MIN_AGE_MS + 20_000;

fn read(fixture: &Fixture, room: &str, selection: NoticeSelection) -> Option<Json> {
    let page = agent_notices(&fixture.0, caller(), room, selection, NOW).unwrap()?;
    let wire = page.finish(&fixture.0, NOW, || true).unwrap().unwrap();
    Some(serde_json::from_str(wire.get()).unwrap())
}

fn ids(page: &Json) -> Vec<&str> {
    page["sourceReferences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reference| reference["messageId"].as_str().unwrap())
        .collect()
}

fn history(stale: bool) -> NoticeSelection {
    NoticeSelection::History {
        before: None,
        stale,
    }
}

#[test]
fn notice_history_hides_answered_versions_and_lists_stale_separately() {
    let fixture = Fixture::new();
    let db = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&db, "work", json!({}));
    room(
        &db,
        "private",
        json!({"kind":"dm", "dm":["somebody-else", "third"]}),
    );
    message(&db, "work", "pending", 9., json!({}));
    message(&db, "work", "stale", 8., json!({}));
    message(&db, "work", "answered", 4., json!({}));
    message(
        &db,
        "work",
        "linked",
        5.,
        json!({
            "from":{"kind":"agent","sessionId":"retired-seat"},
            "replyTo":"different-request","alsoAnswers":["answered"]
        }),
    );
    message(
        &db,
        "work",
        "for-other",
        10.,
        json!({"to":["somebody-else"]}),
    );
    fixture.document(
        "chatrooms.json.retired.json",
        json!([
            {"sessionId":"retired-seat","successorId":SEAT,"rooms":[]}
        ]),
    );
    let stale = agent_exact_message(&fixture.0, caller(), "work", "stale")
        .unwrap()
        .unwrap();
    assert!(matches!(
        stale
            .resolve_notice(
                &fixture.0,
                NoticeAction::Stale,
                "synthetic-token",
                || NOW,
                || true
            )
            .unwrap(),
        NoticeOutcome::Saved(_)
    ));
    assert_eq!(
        ids(&read(&fixture, "work", history(false)).unwrap()),
        ["pending"]
    );
    assert_eq!(
        ids(&read(&fixture, "work", history(true)).unwrap()),
        ["stale"]
    );
    assert!(read(&fixture, "private", history(false)).is_none());
    assert!(!fixture.0.join("chat-last-seen.json").exists());
    assert!(!fixture.0.join("chat-pending-delivery.db").exists());

    let snapshot = agent_notices(&fixture.0, caller(), "work", history(false), NOW)
        .unwrap()
        .unwrap();
    db.db
        .execute(
            "UPDATE messages SET data=json_set(data, '$.text','changed') WHERE id='pending'",
            [],
        )
        .unwrap();
    assert!(snapshot.finish(&fixture.0, NOW, || true).unwrap().is_none());
}

#[test]
fn bulk_keeps_peer_preview_recent_and_pages_archived_owner_requests_at_timestamp_ties() {
    let fixture = Fixture::new();
    fixture.document(
        "employee-alert-preferences.json",
        json!({"schema":1,"employees":{EMPLOYEE:{"mode":"ring","at":1}}}),
    );
    let db = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&db, "work", json!({}));
    for index in 0..1001 {
        message(&db, "work", &format!("request-{index:04}"), 4., json!({}));
    }
    message(
        &db,
        "work",
        "peer",
        9.,
        json!({"from":{"kind":"agent","sessionId":"peer-seat"}}),
    );
    message(
        &db,
        "work",
        "own",
        8.,
        json!({"from":{"kind":"agent","sessionId":SEAT}}),
    );
    let bulk = |humans, before| NoticeSelection::Bulk {
        cutoff: 10,
        humans,
        before,
    };
    let recent = read(&fixture, "work", bulk(false, None)).unwrap();
    assert_eq!(ids(&recent), ["peer"]);
    assert!(recent["next"].is_null());

    let first = read(&fixture, "work", bulk(true, None)).unwrap();
    assert_eq!(ids(&first).len(), 1001);
    assert_eq!(ids(&first)[0], "peer");
    let cursor: Cursor = serde_json::from_value(first["next"].clone()).unwrap();
    assert_eq!(cursor.id, "request-0001");
    let last = read(&fixture, "work", bulk(true, Some(cursor))).unwrap();
    assert_eq!(ids(&last), ["request-0000"]);
    assert!(last["next"].is_null());
}
