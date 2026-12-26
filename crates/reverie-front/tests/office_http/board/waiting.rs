use super::{Fixture, INVITED, PASSWORD, Running, account, seed};
use reverie_contracts::board_attention::WAITING_PATH;
use reverie_core::chat_window::MAX_MESSAGES_PER_ROOM;
use reverie_store::chat_database::{Store, WindowInput, WindowMessage, WindowRoom};
use serde_json::{Value, json};
use std::fs;

#[tokio::test]
async fn native_waiting_reads_committed_decisions_and_the_recent_poll_window() {
    let data = Fixture::new();
    seed(&data);
    data.write(
        "board.json",
        json!({"version":1, "rev":7, "issues":[], "milestones":[], "wins":[], "blockers":[],
            "agents":{}, "marks":[], "plans":{}, "decisions":[
            {"id":"d-open","text":"Ship?","at":10},
            {"id":"d-closed","text":"Finished","at":11,"clearedAt":12}
        ]}),
    );
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("limited", 1),
    );
    data.roster(false);
    seed_polls(&data);
    let path = data.0.join("board.json");
    let original = fs::read(&path).unwrap();
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("limited", PASSWORD).await.cookie();

    assert_eq!(running.call("GET", WAITING_PATH, "", &[]).await.status, 401);
    assert_eq!(
        running
            .call("GET", WAITING_PATH, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    let headers = [("cookie", owner.as_str())];
    let response = running.call("GET", WAITING_PATH, "", &headers).await;
    assert_eq!(response.status, 200, "{}", response.json);
    assert_eq!(
        response.json["data"],
        json!({
            "count":2, "decisions":1, "polls":1, "items":[
                {"kind":"poll","key":"office:live","text":"A live poll","at":2000.0,"roomId":"office","messageId":"live"},
                {"kind":"decision","key":"d-open","text":"Ship?","at":10.0}
            ]
        })
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!data.0.join(".board.json.lock").exists());
    running.stop().await;
}

pub(super) fn seed_polls(data: &Fixture) {
    let mut store = Store::open(&data.0.join("chat.db")).unwrap();
    let mut office = vec![
        poll("old", 0, json!({})),
        poll("voted", 1997, json!({"user":["o1"]})),
        poll("retired", 1998, json!({})),
        poll("deleted", 1999, json!({})),
        poll("live", 2000, json!({})),
    ];
    for index in [0, 3, 4] {
        office[index]["pinned"] = json!({"at":3,"by":"Owner"});
        office[index]["text"] = json!("Pinned board brief");
    }
    office[2]["poll"]["closed"] = json!({"at":1998,"by":"user"});
    office[3]["deleted"] = json!({"at":1999,"by":"user"});
    office.extend((1..MAX_MESSAGES_PER_ROOM).map(
        |at| json!({"id":format!("plain-{at}"),"at":at,"text":"Plain","from":{"name":"Owner"}}),
    ));
    let sources = [office, vec![poll("hidden", 2001, json!({}))]];
    let rows = [
        r#"{"id":"office","name":"Office","createdAt":1,"members":[
            {"sessionId":"session-casey","role":"coordinator"},
            {"sessionId":"session-guest","role":"coordinator","addedBy":"session-casey"}
        ]}"#,
        r#"{"id":"old-room","name":"Archived","createdAt":2,"archivedAt":3}"#,
    ];
    let live = ["office".to_owned(), "old-room".to_owned()];
    let wires: Vec<Vec<_>> = sources
        .iter()
        .map(|messages| messages.iter().map(Value::to_string).collect())
        .collect();
    let selected = live
        .iter()
        .zip(rows)
        .enumerate()
        .map(|(index, (id, data))| WindowRoom {
            id,
            data,
            week: None,
            messages: sources[index]
                .iter()
                .zip(&wires[index])
                .map(|(message, data)| WindowMessage {
                    id: message["id"].as_str().unwrap(),
                    data,
                })
                .collect(),
            visible: None,
        })
        .collect();
    store
        .sync_window(
            WindowInput {
                live: &live,
                limit: MAX_MESSAGES_PER_ROOM as usize,
                selected,
            },
            None,
        )
        .unwrap();
    assert!(store.message("office", "old").unwrap().is_some());
}

fn poll(id: &str, at: u32, votes: Value) -> Value {
    json!({
        "id":id,"at":at,"text":"A live poll","from":{"name":"Owner"},
        "poll":{"question":"A live poll","options":[{"id":"o1","label":"Yes"}],"votes":votes}
    })
}
