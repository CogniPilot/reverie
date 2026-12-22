use super::{Fixture, INVITED, PASSWORD, Running, account};
use serde_json::{Value, json};
use std::fs;

#[path = "board/callers.rs"]
mod callers;
#[path = "board/decisions.rs"]
mod decisions;
#[path = "board/view.rs"]
mod view;
#[path = "board/waiting.rs"]
mod waiting;
#[path = "board/writes.rs"]
mod writes;

const ISSUES: &str = "/api/board/issues";
const IDENTITY: &str = "/api/board/identity";

fn issue(id: &str, status: &str, owner: &str) -> Value {
    json!({
        "id": id, "title": " Card title ", "status": status, "owner": owner,
        "tags":["release"], "createdAt":1, "updatedAt":2
    })
}

fn seed(data: &Fixture) {
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        "company.json",
        json!({"employees":[
            {"id":"employee-casey","name":"Casey & Li"},
            {"id":"employee-foreign","name":"Casey & Li","owner":"foreign"},
            {"id":"a","name":"Duplicate"},
            {"id":"b","name":"Duplicate"}
        ]}),
    );
    data.write(
        "board.json",
        json!({
            "version":1, "rev":7, "issues":[
                issue("i:one", "doing", "employee-casey"),
                issue("i-two", "todo", "employee-casey"),
                issue("i-three", "blocked", "a"),
            ], "milestones":[], "wins":[], "blockers":[], "decisions":[],
            "agents":{}, "marks":[], "plans":{}
        }),
    );
}

#[tokio::test]
async fn native_board_serves_the_existing_owner_filters_and_exact_cards() {
    let data = Fixture::new();
    seed(&data);
    let bytes = fs::read(data.0.join("board.json")).unwrap();
    let running = Running::start(&data.0).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let headers = [("cookie", cookie.as_str())];

    let list = running.call("GET", ISSUES, "", &headers).await;
    assert_eq!(list.status, 200);
    assert_eq!(list.headers["cache-control"], "no-store");
    assert_eq!(list.json["data"]["issues"].as_array().unwrap().len(), 3);
    let selected = running
        .call(
            "GET",
            &format!(
                "{ISSUES}?owner=Casey+%26+Li&status=todo&status=doing&fields=id,title&tag=release"
            ),
            "",
            &headers,
        )
        .await;
    assert_eq!(selected.status, 200, "{}", selected.json);
    assert_eq!(
        selected.json["data"],
        json!({"rev":7,"issues":[
            {"id":"i:one","title":"Card title"}, {"id":"i-two","title":"Card title"},
        ]})
    );

    let exact = running
        .call("GET", &format!("{ISSUES}/i%3Aone"), "", &headers)
        .await;
    assert_eq!(exact.status, 200);
    assert_eq!(exact.json["data"]["rev"], 7);
    assert_eq!(exact.json["data"]["item"]["scale"], "day");
    assert_eq!(exact.json["data"]["item"]["links"], json!([]));
    assert_eq!(fs::read(data.0.join("board.json")).unwrap(), bytes);
    assert!(!data.0.join(".board.json.lock").exists());

    for suffix in [
        "?mine=true",
        "?owner=Duplicate",
        "?fields=",
        "?owner=%xx",
        "?bad=x",
    ] {
        let rejected = running
            .call("GET", &format!("{ISSUES}{suffix}"), "", &headers)
            .await;
        assert_eq!(rejected.status, 400, "{suffix}: {}", rejected.json);
    }
    let absent = running
        .call("GET", &format!("{ISSUES}/missing"), "", &headers)
        .await;
    assert_eq!(absent.status, 404);
    running.stop().await;
}

#[tokio::test]
async fn native_board_refuses_unverified_or_limited_readers_and_preserves_bad_files() {
    let data = Fixture::new();
    seed(&data);
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("limited", 1),
    );
    data.roster(false);
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("limited", PASSWORD).await.cookie();
    assert_eq!(running.call("GET", ISSUES, "", &[]).await.status, 401);
    assert_eq!(
        running
            .call("GET", ISSUES, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    let mixed = running
        .call(
            "GET",
            ISSUES,
            "",
            &[("cookie", &owner), ("x-reverie-parent-session", "other")],
        )
        .await;
    assert_eq!(mixed.status, 403);

    data.write("board.json", json!({"version":1,"rev":8,"issues":[null]}));
    let invalid = fs::read(data.0.join("board.json")).unwrap();
    data.write(
        "company.json",
        json!({"settings":[
            {"owner":"other","ownerName":"Separate workspace"},
            {"ownerName":"Shared Office"},
        ]}),
    );
    assert_eq!(running.call("GET", IDENTITY, "", &[]).await.status, 401);
    assert_eq!(
        running
            .call("GET", IDENTITY, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    let identity = running
        .call("GET", IDENTITY, "", &[("cookie", &owner)])
        .await;
    assert_eq!(identity.status, 200);
    assert_eq!(
        identity.json["data"],
        json!({"identity":{"kind":"owner","name":"Shared Office"}})
    );
    assert_eq!(
        running
            .call("GET", ISSUES, "", &[("cookie", &owner)])
            .await
            .status,
        503
    );
    assert_eq!(fs::read(data.0.join("board.json")).unwrap(), invalid);
    fs::remove_file(data.0.join("board.json")).unwrap();
    let empty = running.call("GET", ISSUES, "", &[("cookie", &owner)]).await;
    assert_eq!(empty.status, 200);
    assert_eq!(empty.json["data"], json!({"rev":0,"issues":[]}));
    assert!(!data.0.join("board.json").exists());
    running.stop().await;
}
