use super::*;
use crate::{
    chat_database::office_rooms::{
        EmployeeDraft, EmployeePost, LiveChat, agent_delivery_status, agent_exact_message,
    },
    chat_pending_delivery::{NATIVE_POST, Receipt, State, Store as Ledger, WakeClaim},
};

const RECIPIENT: &str = "11111111-aaaa-4aaa-8aaa-111111111111";

fn recipient() -> Caller {
    Request {
        session: Some(RECIPIENT),
        parent: Some(RECIPIENT),
        service_present: false,
        owner: None,
        workspace: Workspace::Shared,
    }
    .admit(
        Session {
            id: RECIPIENT,
            owner: None,
            pid: Some(4.),
            exited: false,
        },
        std::iter::once(Employee {
            id: "employee-recipient",
            session: RECIPIENT,
            owner: None,
            stopped: false,
            vacation: false,
            migrating: false,
        }),
    )
    .unwrap()
    .1
}

fn status(fixture: &Fixture, caller: Caller) -> Json {
    let result = agent_delivery_status(&fixture.0, &caller)
        .unwrap()
        .finish(&fixture.0, || true)
        .unwrap()
        .unwrap();
    serde_json::from_str(result.get()).unwrap()
}

fn setup(fixture: &Fixture) -> Store {
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(
        &store,
        "work",
        json!({
            "name":"Office","wake":"mentions","members":[
                {"sessionId":SEAT,"lastName":"Casey"},
                {"sessionId":RECIPIENT,"lastName":"Reviewer","notify":"mentions"},
                {"sessionId":"post-only","postOnly":true},
                {"sessionId":"user"},
            ]
        }),
    );
    store
}

#[test]
fn native_post_publishes_exact_recipient_receipts_that_survive_reopen_and_settle_once() {
    let fixture = Fixture::new();
    let _store = setup(&fixture);
    let mut writer = LiveChat::new(fixture.0.clone());
    let plan: EmployeeDraft =
        serde_json::from_value(json!({"text":"An update for review"})).unwrap();
    let outcome = writer
        .append_employee("work", &caller(), plan, 50, || true)
        .unwrap();
    let EmployeePost::Saved(wire) = outcome else {
        panic!("expected saved message");
    };
    let value: Json = serde_json::from_str(wire.get()).unwrap();
    let id = value["message"]["id"].as_str().unwrap();
    drop(writer);
    let (ledger, _) = Ledger::open(&fixture.0.join("chat-pending-delivery.db"), false).unwrap();
    let rows = ledger.list().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session_id, RECIPIENT);
    assert_eq!(rows[0].message_id, id);
    assert!(rows[0].passive);
    assert!(rows[0].id.starts_with(NATIVE_POST));
    assert_eq!(status(&fixture, caller())["pending"], 0);
    let read = status(&fixture, recipient());
    assert_eq!(read["pending"], 1);
    assert_eq!(read["queuedSources"][0]["messageId"], id);
    let exact = || {
        agent_exact_message(&fixture.0, recipient(), "work", id)
            .unwrap()
            .unwrap()
    };
    assert!(!exact().acknowledge(&fixture.0, 60, || false).unwrap());
    assert_eq!(status(&fixture, recipient())["pending"], 1);
    assert!(exact().acknowledge(&fixture.0, 61, || true).unwrap());
    assert!(exact().acknowledge(&fixture.0, 62, || true).unwrap());
    assert!(ledger.list().unwrap().is_empty());
    assert_eq!(status(&fixture, recipient())["pending"], 0);
}

#[test]
fn rolled_back_sources_and_prepared_receipts_are_hidden_from_every_queue_reader() {
    let fixture = Fixture::new();
    let store = setup(&fixture);
    let file = fixture.0.join("chat-pending-delivery.db");
    let (ledger, _) = Ledger::open(&file, false).unwrap();
    ledger
        .add(&Receipt {
            id: format!("{NATIVE_POST}interrupted-post"),
            session_id: RECIPIENT.into(),
            room_id: "work".into(),
            message_id: "missing-source".into(),
            passive: false,
            at: 40.,
            state: State::Queued,
        })
        .unwrap();
    assert!(ledger.list().unwrap().is_empty());
    assert_eq!(status(&fixture, recipient())["pending"], 0);

    store
        .db
        .execute_batch(
            "CREATE TRIGGER reject_native_post BEFORE INSERT ON messages
        BEGIN SELECT RAISE(ABORT, 'fixture rejects message'); END;",
        )
        .unwrap();
    let mut writer = LiveChat::new(fixture.0.clone());
    let plan: EmployeeDraft =
        serde_json::from_value(json!({"text":"@Reviewer rollback fixture"})).unwrap();
    assert!(matches!(
        writer
            .append_employee("work", &caller(), plan, 50, || true)
            .unwrap(),
        EmployeePost::Refused
    ));
    let raw = rusqlite::Connection::open(&file).unwrap();
    let persisted: i64 = raw
        .query_row("SELECT count(*) FROM pending", [], |row| row.get(0))
        .unwrap();
    assert_eq!(persisted, 1);
    assert!(ledger.list().unwrap().is_empty());
    assert_eq!(status(&fixture, recipient())["pending"], 0);
    assert_eq!(store.counts().unwrap().messages, 0);
}

#[test]
fn native_batches_reject_stale_sources_without_claiming_the_other_receipts() {
    let fixture = Fixture::new();
    let store = setup(&fixture);
    let mut writer = LiveChat::new(fixture.0.clone());
    let plan = serde_json::from_value(json!({"text":"@Reviewer queued fixture"})).unwrap();
    assert!(matches!(
        writer
            .append_employee("work", &caller(), plan, 50, || true)
            .unwrap(),
        EmployeePost::Saved(_)
    ));
    let file = fixture.0.join("chat-pending-delivery.db");
    let (mut ledger, _) = Ledger::open(&file, false).unwrap();
    let (mut other, _) = Ledger::open(&file, false).unwrap();
    let ready = ledger.list().unwrap().pop().unwrap();
    let stale = format!("{NATIVE_POST}interrupted");
    ledger
        .add(&Receipt {
            id: stale.clone(),
            session_id: RECIPIENT.into(),
            room_id: "work".into(),
            message_id: "unknown-source".into(),
            passive: false,
            at: 51.,
            state: State::Queued,
        })
        .unwrap();
    assert_eq!(
        ledger
            .claim(RECIPIENT, &[ready.id.clone(), stale.clone()])
            .unwrap(),
        Some(WakeClaim::Stale(vec![stale]))
    );
    let batch = [ready.id.clone()];
    store.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(ledger.claim(RECIPIENT, &batch).unwrap().is_none());
    store.db.execute_batch("ROLLBACK").unwrap();
    let lock = rusqlite::Connection::open(&file).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(ledger.claim(RECIPIENT, &batch).unwrap().is_none());
    lock.execute_batch("ROLLBACK").unwrap();
    let rejected = Some(WakeClaim::Stale(batch.to_vec()));
    let accepted = Some(WakeClaim::Ready(reverie_core::chat_delivery::wake_prompt(
        [(ready.room_id.as_str(), ready.message_id.as_str())].into_iter(),
    )));
    assert_eq!(other.claim(SEAT, &batch).unwrap(), rejected);
    assert_eq!(other.claim(RECIPIENT, &batch).unwrap(), accepted);
    assert_eq!(ledger.claim(RECIPIENT, &batch).unwrap(), rejected);
    assert_eq!(
        status(&fixture, recipient())["held"][0]["messageId"],
        ready.message_id
    );
    ledger.requeue_unissued(SEAT, &batch).unwrap();
    assert_eq!(ledger.claim(RECIPIENT, &batch).unwrap(), rejected);
    other.requeue_unissued(RECIPIENT, &batch).unwrap();
    assert_eq!(ledger.claim(RECIPIENT, &batch).unwrap(), accepted);
    assert!(
        agent_exact_message(&fixture.0, recipient(), "work", &ready.message_id)
            .unwrap()
            .unwrap()
            .acknowledge(&fixture.0, 60, || true)
            .unwrap()
    );
    assert_eq!(other.claim(RECIPIENT, &batch).unwrap(), rejected);
}

#[test]
fn claimed_wake_uses_receipts_in_requested_order() {
    let fixture = Fixture::new();
    let (mut ledger, _) = Ledger::open(&fixture.0.join("chat-pending-delivery.db"), false).unwrap();
    let room = "11111111-0000-4000-8000-111111111111";
    let first = "11111111-0000-4000-8000-111111111112";
    let second = "11111111-0000-4000-8000-111111111113";
    for (id, message) in [("first", first), ("second", second)] {
        ledger
            .add(&Receipt {
                id: id.into(),
                session_id: RECIPIENT.into(),
                room_id: room.into(),
                message_id: message.into(),
                passive: false,
                at: 1.,
                state: State::Queued,
            })
            .unwrap();
    }
    let claim = ledger
        .claim(RECIPIENT, &["second".into(), "first".into()])
        .unwrap();
    assert_eq!(
        claim,
        Some(WakeClaim::Ready(format!(
            "Reverie: 2 new. Room/message {room}/{second} {room}/{first}. Run reverie agent chat read --unread -r {room}"
        )))
    );
    assert!(
        ledger
            .list()
            .unwrap()
            .iter()
            .all(|row| row.state == State::Uncertain)
    );
}
