use super::*;
use crate::chat_database::office_rooms::{
    AgentExactMessage, NoticeAction, NoticeOutcome, agent_exact_message,
};

fn exact(fixture: &Fixture, room: &str, id: &str) -> AgentExactMessage {
    agent_exact_message(&fixture.0, caller(), room, id)
        .unwrap()
        .unwrap()
}

#[test]
fn supersession_requires_a_current_eligible_replacement_when_resuming() {
    let fixture = Fixture::new();
    let db = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&db, "joined", json!({}));
    room(&db, "replacement", json!({}));
    message(&db, "joined", "original", 4., json!({}));
    message(&db, "replacement", "next", 5., json!({}));
    let original = exact(&fixture, "joined", "original");
    let replacement = exact(&fixture, "replacement", "next");
    let notice = NoticeAction::Superseded(&replacement);
    let saved = original
        .resolve_notice(&fixture.0, notice, "fixture-token", || 30, || true)
        .unwrap();
    let NoticeOutcome::Saved(saved) = saved else {
        panic!("Expected saved disposition")
    };
    let reply: Json = serde_json::from_str(saved.get()).unwrap();
    assert_eq!(reply["attention"]["disposition"], "superseded");
    assert_eq!(reply["attention"]["replacement"]["messageId"], "next");
    assert!(!saved.get().contains("receiptDigest"));
    let name: Vec<_> = "Casey".encode_utf16().collect();
    let first = startup_unread(&fixture.0, &caller(), &name, 40).unwrap();
    assert_eq!(first.total, 1);
    assert_eq!(first.requests[0].message_id, "next");
    assert!(first.proof.current(&fixture.0));

    let original_room: String = db
        .db
        .query_row("SELECT data FROM rooms WHERE id='replacement'", [], |row| {
            row.get(0)
        })
        .unwrap();
    db.db
        .execute(
            "UPDATE rooms SET data=json_set(data, '$.members', json('[]')) WHERE id='replacement'",
            [],
        )
        .unwrap();
    let revoked = startup_unread(&fixture.0, &caller(), &name, 41).unwrap();
    assert_eq!(revoked.total, 1);
    assert_eq!(revoked.requests[0].message_id, "original");
    assert!(!first.proof.current(&fixture.0));
    db.db
        .execute(
            "UPDATE rooms SET data=?1 WHERE id='replacement'",
            [original_room],
        )
        .unwrap();

    db.db
        .execute(
            "UPDATE messages SET data=json_set(data, '$.text', 'Changed replacement')
         WHERE room_id='replacement' AND id='next'",
            [],
        )
        .unwrap();
    assert!(!first.proof.current(&fixture.0));
    let changed = startup_unread(&fixture.0, &caller(), &name, 42).unwrap();
    assert_eq!(changed.total, 2);
    assert!(
        changed
            .requests
            .iter()
            .any(|item| item.message_id == "original")
    );
}

#[test]
fn resolution_checks_age_eligibility_and_authority_independently_of_delivery() {
    use crate::chat_pending_delivery::Receipt;
    let fixture = Fixture::new();
    let db = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&db, "joined", json!({}));
    room(&db, "archived", json!({"archivedAt":6}));
    message(
        &db,
        "joined",
        "own",
        4.,
        json!({"from":{"kind":"agent","sessionId":SEAT}}),
    );
    message(&db, "joined", "request", 5., json!({}));
    message(&db, "archived", "old", 3., json!({}));
    for (room, id) in [("joined", "own"), ("archived", "old")] {
        assert!(matches!(
            exact(&fixture, room, id)
                .resolve_notice(
                    &fixture.0,
                    NoticeAction::Handled,
                    "read-token",
                    || 40,
                    || true
                )
                .unwrap(),
            NoticeOutcome::Ineligible
        ));
    }
    let request = exact(&fixture, "joined", "request");
    assert!(matches!(
        request
            .resolve_notice(
                &fixture.0,
                NoticeAction::Stale,
                "read-token",
                || 40,
                || true
            )
            .unwrap(),
        NoticeOutcome::TooRecent
    ));
    let (ledger, _) =
        DeliveryStore::open(&fixture.0.join("chat-pending-delivery.db"), false).unwrap();
    ledger
        .add(&Receipt {
            id: "held".into(),
            session_id: SEAT.into(),
            room_id: "joined".into(),
            message_id: "request".into(),
            passive: false,
            at: 5.,
            state: DeliveryState::Uncertain,
        })
        .unwrap();
    let calls = std::cell::Cell::new(0);
    assert!(matches!(
        request
            .resolve_notice(
                &fixture.0,
                NoticeAction::Handled,
                "read-token",
                || 40,
                || {
                    let seen = calls.get();
                    calls.set(seen + 1);
                    seen == 0
                }
            )
            .unwrap(),
        NoticeOutcome::Changed
    ));
    assert!(!fixture.0.join("chat-notice-state.json").exists());
    let after_age = || 72 * 60 * 60 * 1000 + 5;
    assert!(matches!(
        request
            .resolve_notice(
                &fixture.0,
                NoticeAction::Stale,
                "read-token",
                after_age,
                || true
            )
            .unwrap(),
        NoticeOutcome::Saved(_)
    ));
    assert_eq!(ledger.list().unwrap().len(), 1);
    assert!(!fixture.0.join("chat-last-seen.json").exists());
}
