use super::*;
use crate::chat_database::office_rooms::{Audience, RulesObservation, employee_pins, office_pins};

fn pinned(by: &str, at: u64) -> Json {
    json!({"at":at,"by":by,"kind":"user"})
}

#[test]
fn pin_views_are_scoped_ordered_and_leave_delivery_state_alone() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let store = Store::open(&root.join("chat.db")).unwrap();
    room(&store, "rules", json!({}));
    room(&store, "unjoined", json!({"members":[]}));
    room(&store, "other-office", json!({"owner":"other"}));
    for id in ["unjoined", "other-office"] {
        assert!(employee_pins(root, &caller(), id, false).unwrap().is_none());
    }
    message(
        &store,
        "rules",
        "older-message",
        2.,
        json!({"pinned":pinned("Owner", 7)}),
    );
    message(
        &store,
        "rules",
        "earlier-pin",
        3.,
        json!({"pinned":pinned("Owner", 6)}),
    );
    message(
        &store,
        "rules",
        "deleted-pin",
        4.,
        json!({"pinned":pinned("Owner", 8),"deleted":{"at":9}}),
    );
    message(&store, "rules", "unpinned", 5., json!({}));
    fixture.document(
        "chat-last-seen.json",
        json!({SEAT:{"rules":{"at":3,"messageId":"earlier-pin"}}}),
    );
    let seen = fs::read(root.join("chat-last-seen.json")).unwrap();
    let result = employee_pins(root, &caller(), "rules", false)
        .unwrap()
        .unwrap()
        .finish(root, || true)
        .unwrap()
        .unwrap();
    let result: Json = serde_json::from_str(result.get()).unwrap();
    let pins = result["pins"].as_array().unwrap();
    assert_eq!(pins.len(), 2);
    assert_eq!(pins[0]["id"], "older-message");
    assert_eq!(pins[1]["id"], "earlier-pin");
    assert_eq!(fs::read(root.join("chat-last-seen.json")).unwrap(), seen);
    assert!(!root.join("chat-pending-delivery.db").exists());
    let human = office_pins(root, "rules", Audience::Shared)
        .unwrap()
        .unwrap()
        .finish(root, || true)
        .unwrap()
        .unwrap();
    assert!(!human.get().contains("owner_typed"));
    assert!(human.get().contains("older-message"));
}

#[test]
fn adding_a_pin_or_revoking_room_membership_invalidates_the_observation() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let store = Store::open(&root.join("chat.db")).unwrap();
    room(&store, "rules", json!({"name":" Rules "}));
    message(
        &store,
        "rules",
        "original",
        2.,
        json!({"pinned":pinned("Owner", 8)}),
    );
    let original = employee_pins(root, &caller(), "rules", false)
        .unwrap()
        .unwrap();
    message(
        &store,
        "rules",
        "different",
        3.,
        json!({"pinned":pinned("Owner", 9)}),
    );
    assert!(original.finish(root, || true).unwrap().is_none());
    let fresh = employee_pins(root, &caller(), "rules", false)
        .unwrap()
        .unwrap();
    store
        .db
        .execute(
            "UPDATE rooms SET data=json_set(data,'$.members',json('[]')) WHERE id='rules'",
            [],
        )
        .unwrap();
    assert!(fresh.finish(root, || true).unwrap().is_none());
    assert!(
        employee_pins(root, &caller(), "rules", false)
            .unwrap()
            .is_none()
    );
}

#[test]
fn startup_uses_only_visible_live_rules_and_rechecks_the_referenced_pin() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let store = Store::open(&root.join("chat.db")).unwrap();
    for (id, scope) in [
        ("unjoined", json!({"name":"rules","members":[]})),
        ("archived", json!({"name":"rules","archivedAt":3})),
        ("rules-id", json!({"name":" RuLES\u{a0}"})),
    ] {
        room(&store, id, scope);
        message(
            &store,
            id,
            id,
            2.,
            json!({"text":"Read the rules","pinned":pinned("Owner", 8)}),
        );
    }
    let recent = RulesObservation::read(root, &caller()).unwrap();
    assert_eq!(
        recent.hint().line().as_deref(),
        Some("Read the pinned rules with `reverie agent chat pins --room=rules-id`.")
    );
    let mut proof = ChatProof::default();
    proof.rules(recent);
    assert!(proof.current(root));
    room(&store, "second-rules", json!({"name":"Rules"}));
    assert!(RulesObservation::read(root, &caller()).is_none());
    assert!(!proof.current(root));
    store
        .db
        .execute("DELETE FROM rooms WHERE id='second-rules'", [])
        .unwrap();
    assert!(proof.current(root));
    store
        .db
        .execute(
            "UPDATE messages SET data=json_remove(data,'$.pinned') WHERE room_id='rules-id'",
            [],
        )
        .unwrap();
    assert!(!proof.current(root));
    let recent = RulesObservation::read(root, &caller()).unwrap();
    assert_eq!(
        recent.hint().line().as_deref(),
        Some("Read the recent rules with `reverie agent chat read --room=rules-id`.")
    );
}

#[test]
fn recent_rules_are_bounded_and_require_a_room_wide_message() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let store = Store::open(&root.join("chat.db")).unwrap();
    room(&store, "rules", json!({}));
    message(
        &store,
        "rules",
        "directed",
        2.,
        json!({"to":["another-session"], "pinned":pinned("Owner", 4)}),
    );
    message(
        &store,
        "rules",
        "system",
        3.,
        json!({"from":{"kind":"system"}}),
    );
    assert!(RulesObservation::read(root, &caller()).is_none());
    message(&store, "rules", "standing-rule", 4., json!({}));
    for index in 5..204 {
        message(
            &store,
            "rules",
            &format!("system-{index}"),
            f64::from(index),
            json!({"from":{"kind":"system"}}),
        );
    }
    let recent = RulesObservation::read(root, &caller()).unwrap();
    assert_eq!(
        recent.hint().line().as_deref(),
        Some("Read the recent rules with `reverie agent chat read --room=rules --limit 200`.")
    );
    let mut proof = ChatProof::default();
    proof.rules(recent);
    message(
        &store,
        "rules",
        "system-last",
        204.,
        json!({"from":{"kind":"system"}}),
    );
    assert!(RulesObservation::read(root, &caller()).is_none());
    assert!(!proof.current(root));
}
