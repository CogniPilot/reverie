use super::*;
use crate::chat_database::office_rooms::{
    PageSelection, Presentation, agent_directory, agent_page,
};

const OWNER_EVIDENCE: Presentation = Presentation {
    owner_evidence: true,
    phone_at: None,
};

fn unread(fixture: &Fixture, room: &str, current: impl FnOnce() -> bool) -> Option<Json> {
    let actor = caller();
    let page = agent_page(
        &fixture.0,
        &actor,
        room,
        PageSelection::Unread { limit: 1 },
        OWNER_EVIDENCE,
    )
    .unwrap()?;
    page.finish(&fixture.0, &actor, current)
        .ok()
        .flatten()
        .map(|body| serde_json::from_str(body.get()).unwrap())
}

#[test]
fn agent_unread_advances_in_committed_equal_time_order_and_retains_protected_delivery() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "joined", json!({}));
    message(&store, "joined", "a", 10., json!({}));
    message(&store, "joined", "b", 10., json!({}));
    message(
        &store,
        "joined",
        "c",
        10.,
        json!({"from":{"kind":"agent","sessionId":SEAT}}),
    );
    message(&store, "joined", "d", 10., json!({"deleted":{"at":15}}));
    message(
        &store,
        "joined",
        "e",
        10.,
        json!({"from":{"kind":"system"}}),
    );
    fixture.document(
        "chat-last-seen.json",
        json!({SEAT:{"joined":{"at":10,"messageId":"a"}}}),
    );
    let (delivery, _) =
        DeliveryStore::open(&fixture.0.join("chat-pending-delivery.db"), false).unwrap();
    delivery
        .add(&crate::chat_pending_delivery::Receipt {
            id: "uncertain".into(),
            session_id: SEAT.into(),
            room_id: "joined".into(),
            message_id: "b".into(),
            passive: false,
            at: 10.,
            state: DeliveryState::Uncertain,
        })
        .unwrap();
    assert!(unread(&fixture, "joined", || false).is_none());
    let view = unread(&fixture, "joined", || true).unwrap();
    assert_eq!(view["messages"][0]["id"], "b");
    assert_eq!(view["previousCursor"]["messageId"], "a");
    assert_eq!(view["cursor"]["messageId"], "b");
    assert_eq!(view["more"], false);
    let next = unread(&fixture, "joined", || true).unwrap();
    assert_eq!(next["messages"], json!([]));
    assert_eq!(next["cursor"]["messageId"], "b");
    assert_eq!(delivery.list().unwrap().len(), 1);
}

#[test]
fn agent_directory_and_projection_use_membership_and_current_owner_proof() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "joined", json!({}));
    room(&store, "foreign", json!({"owner":"different"}));
    room(&store, "other-dm", json!({"kind":"dm","dm":["a","b"]}));
    message(
        &store,
        "joined",
        "a",
        5.,
        json!({
            "from":{"kind":"user","name":"Owner","humanId":"owner","mark":"owner_typed",
                    "authenticatedOwner":true},
            "phoneWakes":[SEAT],"attachments":[{"id":"file","name":"safe.txt","path":"/private/file"}]
        }),
    );
    let actor = caller();
    let rooms = agent_directory(&fixture.0, &actor, Some("self"), None)
        .unwrap()
        .finish(&fixture.0)
        .unwrap()
        .unwrap();
    let rooms: Json = serde_json::from_str(rooms.get()).unwrap();
    assert_eq!(rooms["rooms"].as_array().unwrap().len(), 1);
    assert_eq!(rooms["rooms"][0]["id"], "joined");
    let page = unread(&fixture, "joined", || true).unwrap();
    assert_eq!(page["messages"][0]["from"]["authenticatedOwner"], false);
    assert!(page["messages"][0].get("phoneWakes").is_none());
    assert!(page["messages"][0]["attachments"][0].get("path").is_none());
    fixture.document("owner-auth.json", json!({
        "version":1,"epoch":1,"username":"owner","mustChange":false,"passwordChangedAt":0,
        "policy":"enforce","password":{"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"aa","hash":"bb"},
        "recovery":[],"devices":[],"services":[]
    }));
    let page = agent_page(
        &fixture.0,
        &actor,
        "joined",
        PageSelection::Recent {
            since: None,
            limit: 1.,
        },
        OWNER_EVIDENCE,
    )
    .unwrap()
    .unwrap();
    let view = page.finish(&fixture.0, &actor, || true).unwrap().unwrap();
    let view: Json = serde_json::from_str(view.get()).unwrap();
    assert_eq!(view["messages"][0]["from"]["authenticatedOwner"], true);

    let queued = agent_page(
        &fixture.0,
        &actor,
        "joined",
        PageSelection::Recent {
            since: None,
            limit: 1.,
        },
        OWNER_EVIDENCE,
    )
    .unwrap()
    .unwrap();
    fixture.document(
        "owner-auth.json",
        json!({"version":1,"epoch":2,"mustChange":true}),
    );
    let view = queued.finish(&fixture.0, &actor, || true).unwrap().unwrap();
    let view: Json = serde_json::from_str(view.get()).unwrap();
    assert_eq!(view["messages"][0]["from"]["authenticatedOwner"], false);
    assert!(unread(&fixture, "foreign", || true).is_none());
}
