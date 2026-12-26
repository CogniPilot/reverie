use super::{Fixture, INVITED, Running, Writer, account, audit, json, seed};
use reverie_core::chat_window::MAX_MESSAGES_PER_ROOM;
use reverie_store::chat_database::{Store, WindowInput, WindowMessage, WindowRoom};
use serde_json::Value;

const FOCUS: &str = "/api/board/agents/employee-casey";
const POLL: &str = "/api/board/polls/office%3Awork/message%3Aone/note";
const DELETED: &str = "/api/board/polls/office%3Awork/deleted/note";
const ARCHIVED: &str = "/api/board/polls/office%3Awork/old/note";

#[tokio::test]
async fn standalone_board_notes_survive_restart_with_canonical_attribution() {
    let data = fixture();
    let office = Running::start(&data.0).await;
    let writer = Writer::login(&office, "owner").await;
    let focus = writer
        .save(
            "PUT",
            FOCUS,
            json!({
                "ifRev":7, "focus":" Check the release ", "receipts":[" i-evidence "]
            }),
            8,
        )
        .await;
    assert_eq!(focus["focus"], "Check the release");
    assert_eq!(focus["receipts"], json!(["i-evidence"]));
    assert_eq!(focus["updatedBy"], "owner");
    let poll = writer
        .save(
            "PUT",
            POLL,
            json!({
                "ifRev":8, "summary":"Prepared", "recommendation":{"option":"YES"}
            }),
            9,
        )
        .await;
    assert_eq!(
        poll["recommendation"],
        json!({"option":"option-one", "reason":"", "by":"Owner Example"})
    );
    assert_eq!(poll["updatedBy"], "owner");
    office.stop().await;

    let office = Running::start(&data.0).await;
    let writer = Writer::login(&office, "owner").await;
    for (path, item) in [(FOCUS, focus), (POLL, poll)] {
        let read = office.call("GET", path, "", &writer.headers()).await;
        assert_eq!(read.status, 200, "{}", read.json);
        assert_eq!(read.json["data"], json!({"rev":9, "item":item}));
    }
    let records = audit(&data);
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["action"], "board-agent-update");
    assert_eq!(records[0]["member"], "employee-casey");
    assert_eq!(records[1]["action"], "board-poll-note");
    assert_eq!(records[1]["roomId"], "office:work");
    assert_eq!(records[1]["messageId"], "message:one");
    office.stop().await;
}

#[tokio::test]
async fn standalone_notes_refuse_stale_revisions_missing_targets_and_limited_callers() {
    let data = fixture();
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("limited", 1),
    );
    data.roster(false);
    let office = Running::start(&data.0).await;
    let limited = Writer::login(&office, "limited").await;
    let owner = Writer::login(&office, "owner").await;
    assert_eq!(
        office
            .call("GET", POLL, "", &limited.headers())
            .await
            .status,
        403
    );
    assert_eq!(limited.send("PUT", FOCUS, json!({})).await.status, 403);
    for (path, payload, status) in [
        (FOCUS, json!({"ifRev":6,"focus":"Stale"}), 409),
        (POLL, json!({"recommendation":{"option":"invalid"}}), 400),
        (DELETED, json!({"summary":"Deleted"}), 404),
        (ARCHIVED, json!({"summary":"Outside the live window"}), 404),
        (
            "/api/board/agents/employee-foreign",
            json!({"focus":"Foreign"}),
            404,
        ),
    ] {
        let rejected = owner.send("PUT", path, payload).await;
        assert_eq!(rejected.status, status, "{}", rejected.json);
    }
    assert!(!data.0.join(super::AUDIT).exists());
    office.stop().await;
}

fn fixture() -> Fixture {
    let data = Fixture::new();
    seed(&data);
    data.write(
        "company.json",
        json!({
            "settings":[{"ownerName":"Owner Example"}],
            "employees":[
                {"id":"employee-casey","name":"Casey"},
                {"id":"employee-foreign","name":"Foreign", "owner":"separate"}
            ]
        }),
    );
    seed_polls(&data);
    data
}

fn seed_polls(data: &Fixture) {
    let room = "office:work";
    let live = [room.to_owned()];
    let mut store = Store::open(&data.0.join("chat.db")).unwrap();
    let mut deleted = poll(room, "deleted", 3000);
    deleted["deleted"] = json!({"by":"owner","at":3002});
    let mut messages = vec![
        poll(room, "old", 0),
        poll(room, "message:one", 3001),
        deleted,
    ];
    messages.extend((1..MAX_MESSAGES_PER_ROOM).map(|at| {
        json!({
            "id":format!("plain-{at}"),"roomId":room,"at":at,"text":"Plain","from":{"name":"Owner"}
        })
    }));
    let wires: Vec<_> = messages.iter().map(Value::to_string).collect();
    store
        .sync_window(
            WindowInput {
                live: &live,
                limit: MAX_MESSAGES_PER_ROOM as usize,
                selected: vec![WindowRoom {
                    id: room,
                    data: r#"{"id":"office:work","name":"Work","createdAt":1}"#,
                    week: None,
                    messages: messages
                        .iter()
                        .zip(&wires)
                        .map(|(message, data)| WindowMessage {
                            id: message["id"].as_str().unwrap(),
                            data,
                        })
                        .collect(),
                    visible: None,
                }],
            },
            None,
        )
        .unwrap();
    assert!(store.message(room, "old").unwrap().is_some());
}

fn poll(room: &str, id: &str, at: u32) -> Value {
    json!({
        "id":id,"roomId":room,"at":at,"text":"A live poll","from":{"name":"Owner"},
        "poll":{"question":"A live poll","options":[{"id":"option-one","label":"Yes"}],"votes":{}}
    })
}
