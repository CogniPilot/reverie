use super::*;
use crate::{chat_database::office_rooms::agent_delivery_status, chat_pending_delivery::Receipt};

#[test]
fn status_scopes_counts_and_rechecks_room_access_before_showing_holds() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let store = Store::open(&root.join("chat.db")).unwrap();
    room(&store, "joined", json!({}));
    room(&store, "foreign", json!({"owner":"another-company"}));
    let (ledger, _) = DeliveryStore::open(&root.join("chat-pending-delivery.db"), false).unwrap();
    for (id, session, room, message, state) in [
        ("one", SEAT, "joined", "queued", DeliveryState::Queued),
        ("two", SEAT, "joined", "held", DeliveryState::Uncertain),
        ("three", SEAT, "joined", "held", DeliveryState::Uncertain),
        ("four", SEAT, "foreign", "hidden", DeliveryState::Uncertain),
        ("five", "another", "joined", "other", DeliveryState::Queued),
    ] {
        ledger
            .add(&Receipt {
                id: id.into(),
                session_id: session.into(),
                room_id: room.into(),
                message_id: message.into(),
                passive: false,
                at: 4.,
                state,
            })
            .unwrap();
    }
    assert_eq!(
        view(root),
        json!({"blocked":true,"pending":1,"held":[{"roomId":"joined","messageId":"held"}]}),
    );
    let stale = agent_delivery_status(root, &caller()).unwrap();
    store
        .db
        .execute(
            "UPDATE rooms SET data=json_set(data, '$.members', json('[]')) WHERE id='joined'",
            [],
        )
        .unwrap();
    assert!(stale.finish(root, || true).unwrap().is_none());
    assert_eq!(view(root), json!({"blocked":true,"pending":1,"held":[]}));
    assert_eq!(ledger.list().unwrap().len(), 5);
    assert!(!root.join("chat-last-seen.json").exists());
}

#[test]
fn status_does_not_create_or_recover_a_ledger() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let file = root.join("chat-pending-delivery.db");
    assert_eq!(view(root), json!({"blocked":false,"pending":0,"held":[]}));
    assert!(!file.exists());
    fs::write(&file, b"Unreadable ledger").unwrap();
    assert!(agent_delivery_status(root, &caller()).is_err());
    assert_eq!(fs::read(file).unwrap(), b"Unreadable ledger");
}

fn view(root: &Path) -> Json {
    let status = agent_delivery_status(root, &caller()).unwrap();
    serde_json::from_str(status.finish(root, || true).unwrap().unwrap().get()).unwrap()
}
