use super::*;
use crate::{
    chat_database::office_rooms::{
        EmployeePost, LiveChat, NativeWakeBatch, PageSelection, Presentation, agent_exact_message,
        agent_page,
    },
    chat_pending_delivery::{Store as DeliveryStore, WakeClaim},
    phone_modes::{Mode, set_employee_lease},
};

fn mode(fixture: &Fixture, value: Mode, at: f64) {
    set_employee_lease(&fixture.0, EMPLOYEE, value, 1000., at, || true).unwrap();
}

fn display(fixture: &Fixture, room: &str, id: &str, at: Option<u64>) -> Json {
    let source = agent_exact_message(&fixture.0, caller(), room, id)
        .unwrap()
        .unwrap();
    let value = source
        .finish(
            &fixture.0,
            "proof",
            Presentation {
                owner_evidence: false,
                phone_at: at,
            },
        )
        .unwrap()
        .unwrap();
    serde_json::from_str(value.get()).unwrap()
}

#[test]
fn a_persisted_phone_wake_requires_current_opt_in_membership_and_quiet_policy() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "here", json!({}));
    room(&store, "archived", json!({"archivedAt":20}));
    let fields = json!({"phoneWakes":[SEAT], "from":{"kind":"agent","sessionId":"peer"}});
    message(&store, "here", "armed", 21., fields.clone());
    message(
        &store,
        "here",
        "excluded",
        22.,
        json!({"phoneWakes":["other"], "from":{"kind":"agent","sessionId":"peer"}}),
    );
    message(
        &store,
        "here",
        "spoken",
        23.,
        json!({"phoneWakes":[SEAT], "voice":{"kind":"answered"}}),
    );
    message(&store, "archived", "old", 12., fields);
    mode(&fixture, Mode::Ring, 20.);
    assert_eq!(
        display(&fixture, "here", "armed", None)["message"]["phoneWake"],
        false
    );
    assert_eq!(
        display(&fixture, "here", "armed", Some(30))["message"]["phoneWake"],
        true
    );
    assert_eq!(
        display(&fixture, "here", "excluded", Some(30))["message"]["phoneWake"],
        false
    );
    assert_eq!(
        display(&fixture, "here", "spoken", Some(30))["message"]["phoneWake"],
        false
    );
    assert_eq!(
        display(&fixture, "archived", "old", Some(30))["message"]["phoneWake"],
        false
    );
    let caller = caller();
    let result = agent_page(
        &fixture.0,
        &caller,
        "here",
        PageSelection::Recent {
            since: None,
            limit: 5.,
        },
        Presentation {
            owner_evidence: false,
            phone_at: Some(30),
        },
    )
    .unwrap()
    .unwrap()
    .finish(&fixture.0, &caller, || true)
    .unwrap()
    .unwrap();
    let page: Json = serde_json::from_str(result.get()).unwrap();
    assert_eq!(page["messages"][0]["phoneWake"], true);
    assert!(page["messages"][0].get("phoneWakes").is_none());
    mode(&fixture, Mode::Silent, 31.);
    assert_eq!(
        display(&fixture, "here", "armed", Some(32))["message"]["phoneWake"],
        false
    );
}

#[test]
fn native_posts_record_phone_consent_without_resurrecting_muted_traffic() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    let sender = "22222222-bbbb-4bbb-8bbb-222222222222";
    let author = Request {
        session: Some(sender),
        parent: Some(sender),
        service_present: false,
        owner: None,
        workspace: Workspace::Shared,
    }
    .admit(
        Session {
            id: sender,
            owner: None,
            pid: Some(2.),
            exited: false,
        },
        std::iter::once(Employee {
            id: "employee-peer",
            session: sender,
            owner: None,
            stopped: false,
            vacation: false,
            migrating: false,
        }),
    )
    .unwrap()
    .1;
    room(
        &store,
        "here",
        json!({"members":[{"sessionId":SEAT,"lastName":"Casey"},{"sessionId":sender,"lastName":"Peer"}]}),
    );
    fixture.document("company.json", json!({"employees":[{"id":EMPLOYEE,"sessionId":SEAT,"name":"Casey"},{"id":"employee-peer","sessionId":sender,"name":"Peer"}]}));
    let mut writer = LiveChat::new(fixture.0.clone());
    let mut post = |at| {
        let draft = serde_json::from_value(json!({"text":"@Casey check this"})).unwrap();
        let EmployeePost::Saved(message) = writer
            .append_employee("here", &author, draft, at, || true)
            .unwrap()
        else {
            panic!("expected a committed post");
        };
        let response: Json = serde_json::from_str(message.get()).unwrap();
        assert!(response["message"].get("phoneWakes").is_none());
        response["message"]["id"].as_str().unwrap().to_owned()
    };
    mode(&fixture, Mode::Ring, 29.);
    let armed = post(30);
    mode(&fixture, Mode::Silent, 31.);
    let quiet = post(32);
    assert_eq!(
        display(&fixture, "here", &armed, Some(33))["message"]["phoneWake"],
        false
    );
    mode(&fixture, Mode::Ring, 34.);
    assert_eq!(
        display(&fixture, "here", &armed, Some(35))["message"]["phoneWake"],
        true
    );
    assert_eq!(
        display(&fixture, "here", &quiet, Some(35))["message"]["phoneWake"],
        false
    );
    let recipient = caller();
    let batch = NativeWakeBatch::prepare(&fixture.0, &recipient, 35)
        .unwrap()
        .unwrap();
    let (mut ledger, _) =
        DeliveryStore::open(&fixture.0.join("chat-pending-delivery.db"), false).unwrap();
    let rows = ledger.list().unwrap();
    assert_eq!(batch.ids().len(), 1);
    assert!(
        rows.iter()
            .any(|row| row.id == batch.ids()[0] && row.message_id == armed)
    );
    assert!(matches!(
        ledger.claim(recipient.session(), batch.ids()).unwrap(),
        Some(WakeClaim::Ready(_))
    ));
    assert!(batch.still_claimed(&fixture.0, 35).unwrap());
    mode(&fixture, Mode::Silent, 36.);
    assert!(!batch.still_claimed(&fixture.0, 37).unwrap());
    mode(&fixture, Mode::Ring, 38.);
    ledger
        .acknowledge(recipient.session(), "here", &[armed])
        .unwrap();
    assert!(!batch.still_claimed(&fixture.0, 39).unwrap());
    assert!(
        NativeWakeBatch::prepare(&fixture.0, &recipient, 39)
            .unwrap()
            .is_none()
    );
}
