use super::*;
use crate::chat_database::office_rooms::Presentation;
use crate::{
    chat_database::office_rooms::{AgentExactMessage, agent_exact_message},
    chat_pending_delivery::Receipt,
};

struct Chat {
    fixture: Fixture,
    store: Store,
    deliveries: DeliveryStore,
}

impl Chat {
    fn new() -> Self {
        let fixture = Fixture::new();
        let store = Store::open(&fixture.0.join("chat.db")).unwrap();
        room(&store, "joined", json!({}));
        room(&store, "foreign", json!({"owner":"another-company"}));
        message(&store, "joined", "chosen", 4., json!({}));
        message(&store, "joined", "removed", 6., json!({"deleted":true}));
        message(&store, "foreign", "chosen", 4., json!({}));
        let (deliveries, _) =
            DeliveryStore::open(&fixture.0.join("chat-pending-delivery.db"), false).unwrap();
        add_delivery(&deliveries, "exact", SEAT, "joined", "chosen");
        add_delivery(&deliveries, "other-message", SEAT, "joined", "later");
        add_delivery(&deliveries, "other-room", SEAT, "foreign", "chosen");
        add_delivery(
            &deliveries,
            "other-seat",
            "casey-previous",
            "joined",
            "chosen",
        );
        Self {
            fixture,
            store,
            deliveries,
        }
    }

    fn selected(&self) -> AgentExactMessage {
        agent_exact_message(&self.fixture.0, caller(), "joined", "chosen")
            .unwrap()
            .unwrap()
    }

    fn pending(&self) -> Vec<String> {
        self.deliveries
            .list()
            .unwrap()
            .into_iter()
            .map(|row| row.id)
            .collect()
    }
}

fn add_delivery(store: &DeliveryStore, id: &str, session: &str, room: &str, message: &str) {
    store
        .add(&Receipt {
            id: id.into(),
            session_id: session.into(),
            room_id: room.into(),
            message_id: message.into(),
            passive: false,
            at: 4.,
            state: DeliveryState::Uncertain,
        })
        .unwrap();
}

#[test]
fn exact_read_rechecks_its_version_and_only_settles_the_selected_delivery() {
    let chat = Chat::new();
    let root = &chat.fixture.0;
    let stale = chat.selected();
    for (room, id) in [("foreign", "chosen"), ("joined", "removed")] {
        assert!(
            agent_exact_message(root, caller(), room, id)
                .unwrap()
                .is_none()
        );
    }
    chat.store.db.execute(
        "UPDATE messages SET data=json_set(data, '$.text', 'Updated') WHERE room_id='joined' AND id='chosen'",
        [],
    ).unwrap();
    assert!(
        stale
            .finish(root, "proof", Presentation::default())
            .unwrap()
            .is_none()
    );
    assert!(!stale.acknowledge(root, 30, || true).unwrap());
    assert_eq!(chat.pending().len(), 4);
    let audit = root.join("chatrooms.json.audit.jsonl");
    assert!(!audit.exists());
    let current = chat.selected();
    let payload: Json = serde_json::from_str(
        current
            .finish(root, "proof", Presentation::default())
            .unwrap()
            .unwrap()
            .get(),
    )
    .unwrap();
    assert_eq!(payload["message"]["text"], "Updated");
    assert_eq!(payload["readToken"], "proof");
    assert!(current.acknowledge(root, 31, || true).unwrap());
    assert_eq!(
        chat.pending(),
        ["other-message", "other-room", "other-seat"]
    );
    let audit: Json = serde_json::from_str(&fs::read_to_string(audit).unwrap()).unwrap();
    assert_eq!(audit["action"], "exact-read-ack-request");
    assert_eq!(audit["messageId"], "chosen");
    assert!(!root.join("chat-last-seen.json").exists());

    let previous_member = chat.selected();
    chat.store
        .db
        .execute(
            "UPDATE rooms SET data=json_set(data, '$.members', json('[]')) WHERE id='joined'",
            [],
        )
        .unwrap();
    assert!(
        previous_member
            .finish(root, "proof", Presentation::default())
            .unwrap()
            .is_none()
    );
    assert!(!previous_member.acknowledge(root, 32, || true).unwrap());
    assert!(
        agent_exact_message(root, caller(), "joined", "chosen")
            .unwrap()
            .is_none()
    );
}

#[test]
fn exact_ack_preserves_pending_work_after_revocation_and_audit_refusal() {
    let chat = Chat::new();
    let root = &chat.fixture.0;
    let original = chat.pending();
    assert!(!chat.selected().acknowledge(root, 32, || false).unwrap());
    assert_eq!(chat.pending(), original);
    let audit = root.join("chatrooms.json.audit.jsonl");
    let saved = root.join("protected");
    fs::rename(&audit, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, &audit).unwrap();
    let bytes = fs::read(&saved).unwrap();
    assert!(chat.selected().acknowledge(root, 33, || true).is_err());
    assert_eq!(chat.pending(), original);
    assert_eq!(fs::read(saved).unwrap(), bytes);
}

#[test]
fn exact_ack_refuses_a_ledger_trigger_with_other_effects() {
    let chat = Chat::new();
    let root = &chat.fixture.0;
    let original = chat.pending();
    let ledger = rusqlite::Connection::open(root.join("chat-pending-delivery.db")).unwrap();
    ledger
        .execute_batch(
            "CREATE TRIGGER unexpected AFTER DELETE ON pending BEGIN DELETE FROM pending; END;",
        )
        .unwrap();
    assert!(chat.selected().acknowledge(root, 34, || true).is_err());
    assert_eq!(chat.pending(), original);
}
