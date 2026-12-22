use super::*;
mod console;
mod delivery;
mod delivery_publish;
mod employee_post;
mod exact;
mod hook_notes;
mod mutations;
mod notice_pages;
mod notice_resolution;
mod pages;
mod phone;
mod pins;

use crate::chat_database::Store;
use reverie_core::office_access::employee::{Employee, Request, Session, Workspace};
use serde_json::{Value as Json, json};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
};

const SEAT: &str = "11111111-1111-4111-8111-111111111111";
const EMPLOYEE: &str = "employee-casey";

fn caller() -> Caller {
    Request {
        session: Some(SEAT),
        parent: Some(SEAT),
        service_present: false,
        owner: None,
        workspace: Workspace::Shared,
    }
    .admit(
        Session {
            id: SEAT,
            owner: None,
            pid: Some(2.),
            exited: false,
        },
        std::iter::once(Employee {
            id: EMPLOYEE,
            session: SEAT,
            owner: None,
            stopped: false,
            vacation: false,
            migrating: false,
        }),
    )
    .unwrap()
    .1
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let name = crate::worker_storage::instruction_temporary_name().unwrap();
        let root = std::env::temp_dir().join(format!("rsb-{name}"));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn document(&self, name: &str, value: Json) {
        let path = self.0.join(name);
        fs::write(&path, value.to_string()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn room(store: &Store, id: &str, fields: Json) {
    let mut room =
        json!({"id":id,"name":id,"createdAt":1,"members":[{"sessionId":SEAT,"lastName":"Casey"} ]});
    room.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    store
        .db
        .execute(
            "INSERT INTO rooms(id,data) VALUES(?1,?2)",
            params![id, room.to_string()],
        )
        .unwrap();
}

fn message(store: &Store, room: &str, id: &str, at: f64, fields: Json) {
    let mut message = json!({"roomId":room,"id":id,"at":at,"text":"@Casey please check", "to":"all", "from":{"kind":"user","mark":"owner_typed"}});
    message
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    store
        .db
        .execute(
            "INSERT INTO messages(room_id,id,at,data) VALUES(?1,?2,?3,?4)",
            params![room, id, at, message.to_string()],
        )
        .unwrap();
}

#[test]
fn startup_uses_the_read_cursor_and_respects_scope_and_phone_preferences() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "joined", json!({}));
    room(&store, "foreign", json!({"owner":"another-company"}));
    room(
        &store,
        "private",
        json!({"kind":"dm","dm":["other", "third"]}),
    );
    room(
        &store,
        "unjoined",
        json!({"members":[{"sessionId":"another"}]}),
    );
    message(&store, "joined", "z-tied-unread", 4., json!({}));
    message(&store, "joined", "m-cursor", 4., json!({}));
    message(&store, "joined", "a-tied-seen", 4., json!({}));
    message(
        &store,
        "joined",
        "not-for-casey",
        9.,
        json!({"to":["another"]}),
    );
    message(&store, "joined", "already-replied", 5., json!({}));
    message(
        &store,
        "joined",
        "own-reply",
        6.,
        json!({"from":{"kind":"agent","sessionId":SEAT,"employeeId":EMPLOYEE},"replyTo":"already-replied"}),
    );
    message(
        &store,
        "joined",
        "broadcast-system",
        11.,
        json!({"from":{"kind":"system"}}),
    );
    message(&store, "foreign", "foreign-pointer", 15., json!({}));
    message(&store, "private", "private-pointer", 15., json!({}));
    message(&store, "unjoined", "unjoined-pointer", 15., json!({}));
    fixture.document(
        "chat-last-seen.json",
        json!({SEAT:{"joined":{"at":4,"messageId":"m-cursor"}}}),
    );
    let name: Vec<_> = "Casey".encode_utf16().collect();
    let unread = startup_unread(&fixture.0, &caller(), &name, 20).unwrap();
    assert_eq!(unread.total, 1);
    assert_eq!(unread.requests[0].message_id, "z-tied-unread");
    assert_eq!(unread.requests[0].state, "reply-pending");
    fixture.document(
        "employee-alert-preferences.json",
        json!({"schema":1,"employees":{EMPLOYEE:{"mode":"silent","at":6}}}),
    );
    fixture.document(
        "employee-alert-modes.json",
        json!({EMPLOYEE:{"mode":"ring","since":5,"until":30}}),
    );
    message(
        &store,
        "joined",
        "owner-broadcast",
        10.,
        json!({"text":"Hello office"}),
    );
    let unread = startup_unread(&fixture.0, &caller(), &name, 20).unwrap();
    assert_eq!(unread.total, 1);
    assert_eq!(unread.requests[0].message_id, "z-tied-unread");
}

#[test]
fn startup_brief_reads_board_and_unread_without_creating_or_writing_stores() {
    use crate::employee_journal::Journal;
    let fixture = Fixture::new();
    assert!(
        Journal::agent_startup_brief(&fixture.0, &caller(), 20)
            .unwrap()
            .is_none()
    );
    fixture.document(
        "company.json",
        json!({"employees":[{"id":EMPLOYEE,"sessionId":SEAT,"name":"Casey"}]}),
    );
    fixture.document(
        "board.json",
        json!({"version":1,"rev":2,"issues":[
            {"id":"i-active","status":"doing","owner":EMPLOYEE,"title":"Audit the release","createdAt":1,"updatedAt":2},
            {"id":"i-last","status":"done","owner":EMPLOYEE,"title":"Check CI","createdAt":1,"updatedAt":7,"doneAt":7},
        ],"milestones":[],"wins":[],"blockers":[],"decisions":[],"agents":{},"marks":[],"plans":{}}),
    );
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "joined", json!({}));
    message(&store, "joined", "owner-request", 12., json!({}));
    room(&store, "rules-id", json!({"name":"Rules"}));
    message(
        &store,
        "rules-id",
        "rule",
        13.,
        json!({"text":"Check CI","from":{"kind":"agent","sessionId":SEAT},"pinned":{"at":14,"by":"Owner","kind":"user"}}),
    );
    let original = fs::read(fixture.0.join("board.json")).unwrap();
    let first = Journal::agent_startup_brief(&fixture.0, &caller(), 20)
        .unwrap()
        .unwrap();
    assert!(first.current(&fixture.0));
    assert_eq!(first.reply.status, 200);
    let body: Json = serde_json::from_str(&first.reply.body).unwrap();
    let resume = &body["data"]["resume"];
    assert_eq!(resume["activeCard"]["id"], "i-active");
    assert_eq!(resume["lastRecordedCompletion"]["id"], "i-last");
    assert_eq!(resume["requests"][0]["messageId"], "owner-request");
    assert_eq!(resume["requestsCoverage"], "recent-unread");
    assert_eq!(resume["rulesRoomId"], "rules-id");
    assert!(
        body["data"]["text"]
            .as_str()
            .unwrap()
            .contains("reverie agent chat pins --room=rules-id")
    );
    assert_eq!(resume["checkpoint"], Json::Null);
    assert_eq!(fs::read(fixture.0.join("board.json")).unwrap(), original);
    assert!(!fixture.0.join("employee-journal.db").exists());
    assert!(!fixture.0.join("chat-last-seen.json").exists());
    store
        .db
        .execute(
            "UPDATE rooms SET data=json_set(data,'$.members',json('[]')) WHERE id='joined'",
            [],
        )
        .unwrap();
    assert!(!first.current(&fixture.0));
    fixture.document("chat-last-seen.json", json!({SEAT:false}));
    let degraded = Journal::agent_startup_brief(&fixture.0, &caller(), 20)
        .unwrap()
        .unwrap();
    let body: Json = serde_json::from_str(&degraded.reply.body).unwrap();
    assert_eq!(body["data"]["resume"]["activeCard"]["id"], "i-active");
    assert_eq!(body["data"]["resume"]["requestsCoverage"], "unavailable");
    assert_eq!(body["data"]["resume"]["rulesRoomId"], "rules-id");
    fixture.document(
        "company.json",
        json!({"employees":[{"id":EMPLOYEE,"sessionId":SEAT,"name":"Casey"}], "settings":[{"rulesReminder":false}]}),
    );
    assert!(!degraded.current(&fixture.0));
    let disabled = Journal::agent_startup_brief(&fixture.0, &caller(), 20)
        .unwrap()
        .unwrap();
    let body: Json = serde_json::from_str(&disabled.reply.body).unwrap();
    assert!(body["data"]["resume"].get("rulesRoomId").is_none());
    assert!(disabled.current(&fixture.0));
}

#[test]
fn paired_journal_brief_uses_the_same_committed_rules_and_owner_setting() {
    use crate::employee_journal::{AgentRequest, Journal};

    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    let journal = Journal::open(&fixture.0.join("employee-journal.db")).unwrap();
    room(&store, "rules-id", json!({"name":"Rules"}));
    message(
        &store,
        "rules-id",
        "rule",
        2.,
        json!({"text":"Standing rule"}),
    );
    let request = AgentRequest::decode(r#"{"operation":"brief","input":{}}"#)
        .ok()
        .expect("valid brief request");
    let name: Vec<_> = "Casey".encode_utf16().collect();
    let brief = || {
        let reply = journal
            .agent_brief(&caller(), &request, &name, 20, 20, || {
                Some(r#"{"summary":{"total":0,"messages":[]}}"#.into())
            })
            .unwrap();
        serde_json::from_str::<Json>(&reply.body).unwrap()
    };
    let enabled = brief();
    assert_eq!(enabled["data"]["resume"]["rulesRoomId"], "rules-id");
    assert_eq!(enabled["data"]["resume"]["rulesReadLimit"], 1);
    assert!(
        enabled["data"]["text"]
            .as_str()
            .unwrap()
            .contains("reverie agent chat read --room=rules-id")
    );
    fixture.document(
        "company.json",
        json!({"settings":[{"owner":"other","rulesReminder":true},{"rulesReminder":false}]}),
    );
    let disabled = brief();
    assert!(disabled["data"]["resume"].get("rulesRoomId").is_none());
}

#[test]
fn startup_respects_current_notice_versions_and_exposes_uncertain_delivery() {
    use crate::chat_pending_delivery::Receipt;
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "joined", json!({}));
    message(&store, "joined", "resolved", 15., json!({}));
    fixture.document("chat-notice-state.json", json!({"version":1,"records":[{
        "recipient":{"owner":null,"kind":"employee","id":EMPLOYEE},
        "source":{"roomId":"joined","messageId":"resolved","digest":"5f18e3bc402f92c3869c8e0e707d0d1ac700e2de507b0ab4bba4b429f0db4528"},
        "disposition":"handled","recordedAt":16,"proof":{"kind":"exact-read","receiptDigest":"a".repeat(64)}
    }]}));
    let name: Vec<_> = "Casey".encode_utf16().collect();
    assert_eq!(
        startup_unread(&fixture.0, &caller(), &name, 20)
            .unwrap()
            .total,
        0
    );
    store
        .db
        .execute(
            "UPDATE messages SET data=json_set(data,'$.text','@Casey updated') WHERE id='resolved'",
            [],
        )
        .unwrap();
    assert_eq!(
        startup_unread(&fixture.0, &caller(), &name, 20)
            .unwrap()
            .total,
        1
    );
    fixture.document(
        "chat-last-seen.json",
        json!({SEAT:{"joined":{"at":15,"messageId":"resolved"}}}),
    );
    assert_eq!(
        startup_unread(&fixture.0, &caller(), &name, 20)
            .unwrap()
            .total,
        0
    );
    let (ledger, _) =
        DeliveryStore::open(&fixture.0.join("chat-pending-delivery.db"), false).unwrap();
    ledger
        .add(&Receipt {
            id: "receipt".into(),
            session_id: SEAT.into(),
            room_id: "joined".into(),
            message_id: "resolved".into(),
            passive: false,
            at: 15.,
            state: DeliveryState::Uncertain,
        })
        .unwrap();
    let observed = startup_unread(&fixture.0, &caller(), &name, 20).unwrap();
    assert_eq!(observed.total, 1);
    assert_eq!(observed.requests[0].state, "delivery-unconfirmed");
    assert_eq!(ledger.list().unwrap().len(), 1);
}

#[test]
fn journal_source_retains_access_to_archived_rooms_and_rechecks_row_changes() {
    use crate::employee_journal::{AgentRequest, Journal};
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "archived", json!({"archivedAt":20}));
    room(&store, "foreign", json!({"owner":"another-company"}));
    room(
        &store,
        "private",
        json!({"kind":"dm","dm":["other", "third"]}),
    );
    for room_id in ["archived", "foreign", "private"] {
        message(
            &store,
            room_id,
            "same-id",
            12.,
            json!({"from":{"kind":"user","name":"Owner"}}),
        );
    }
    let actor = caller();
    let source = |room_id| {
        let request = AgentRequest::decode(
            &json!({"operation":"source","input":{"roomId":room_id,"messageId":"same-id"}})
                .to_string(),
        )
        .ok()
        .unwrap();
        Journal::agent_query(&fixture.0, &actor, &request, 20).unwrap()
    };
    let accepted = source("archived");
    assert_eq!(accepted.reply.status, 200);
    assert!(accepted.reply.body.contains("@Casey please check"));
    assert!(accepted.current(&fixture.0));
    for room_id in ["foreign", "private", "unknown"] {
        assert_eq!(source(room_id).reply.status, 404);
    }
    store
        .db
        .execute(
            "UPDATE messages SET data=json_set(data,'$.deleted',json('{}')) WHERE room_id='archived'",
            [],
        )
        .unwrap();
    assert!(!accepted.current(&fixture.0));
    assert_eq!(source("archived").reply.status, 404);
    assert!(!fixture.0.join("employee-journal.db").exists());
}

#[test]
fn journal_recall_withholds_shared_quotes_after_membership_changes() {
    use crate::employee_journal::{AgentRequest, Journal, SaveReply, SaveRequest, VisibleMessage};
    let fixture = Fixture::new();
    let chat = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&chat, "joined", json!({}));
    let text = "Remember this: use the fixture vector.";
    message(&chat, "joined", "turn", 25., json!({"text":text}));
    let file = fixture.0.join("employee-journal.db");
    let journal = Journal::open(&file).unwrap();
    let request = SaveRequest {
        owner: String::new(),
        employee_id: "project-collaborator".into(),
        now: 30,
        room_id: "joined".into(),
        turn_id: "turn".into(),
        project: Some("fixture".into()),
        draft: RawValue::from_string(
            json!({"tags":["decision"],"text":"Use the fixture vector","sources":[
                {"roomId":"joined","id":"turn","quote":"fixture vector"}
            ]})
            .to_string(),
        )
        .unwrap(),
    };
    let saved = journal
        .save(request, |room, id| {
            Ok(Some(VisibleMessage {
                id: id.into(),
                room_id: room.into(),
                at: 25.,
                text: text.encode_utf16().collect(),
                from_self: false,
            }))
        })
        .unwrap();
    assert!(matches!(saved, SaveReply::Committed(_)));
    let actor = caller();
    let read = |query| {
        let request = AgentRequest::decode(query).ok().unwrap();
        Journal::agent_query(&fixture.0, &actor, &request, 31).unwrap()
    };
    let recall = || read(r#"{"operation":"recall","input":{"q":"vector","project":"fixture"}}"#);
    let before = fs::read(&file).unwrap();
    let accepted = recall();
    assert_eq!(accepted.reply.status, 200);
    assert!(accepted.reply.body.contains(r#""quote":"fixture vector""#));
    assert!(accepted.current(&fixture.0));
    chat.db
        .execute(
            "UPDATE rooms SET data=json_set(data,'$.members',json('[]')) WHERE id='joined'",
            [],
        )
        .unwrap();
    assert!(!accepted.current(&fixture.0));
    let withheld = recall();
    assert_eq!(withheld.reply.status, 200);
    assert!(withheld.reply.body.contains(r#""quoteWithheld":true"#));
    let page = read(r#"{"operation":"map","input":{"project":"fixture"}}"#);
    assert_eq!(page.reply.status, 200);
    let page: Json = serde_json::from_str(&page.reply.body).unwrap();
    let header = &page["data"]["entries"][0];
    assert_eq!(header["entryId"], 1);
    assert_eq!(header["authorEmployeeId"], "project-collaborator");
    assert_eq!(header["project"], "fixture");
    assert_eq!(fs::read(&file).unwrap(), before);
}
