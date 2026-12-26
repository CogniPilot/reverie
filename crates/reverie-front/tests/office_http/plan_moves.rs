use super::{Fixture, INVITED, PASSWORD, Reply, Running, account};
use reverie_contracts::plan_move_status::{PREVIEW, RECENT};
use serde_json::{Value, json};

fn record(id: &str, phase: &str) -> Value {
    json!({
        "id": id,
        "employeeId": "casey",
        "name": "Casey",
        "oldSession": "before",
        "fromAccount": "first",
        "toAccount": "second",
        "phase": phase,
        "at": 5,
        "requestDigest": "private digest"
    })
}

async fn send(running: &Running, path: &str, who: &str) -> Reply {
    let origin = format!("http://{}", running.authority);
    running
        .call("POST", path, "{}", &[("origin", &origin), ("cookie", who)])
        .await
}

#[tokio::test]
async fn owner_can_list_and_inspect_moves_after_a_restart() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let mut foreign = record("other", "completed");
    foreign["owner"] = json!("other-owner");
    data.write(
        "plan-moves.json",
        json!([
            record("complete", "completed"),
            foreign,
            record("interrupted", "starting")
        ]),
    );
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let recent = send(&running, RECENT, &owner).await;
    assert_eq!(recent.status, 200, "{}", recent.json);
    assert_eq!(recent.headers["cache-control"], "no-store");
    let rows = recent.json["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], "interrupted");
    assert_eq!(rows[0]["phase"], "recovery-required");
    assert_eq!(rows[1]["phase"], "completed");
    assert!(rows[1].get("requestDigest").is_none());

    let selected = send(&running, "/api/plans/moves/complete/status", &owner).await;
    assert_eq!(selected.status, 200);
    assert_eq!(selected.json["data"], rows[1]);
    assert_eq!(
        send(&running, "/api/plans/moves/other/status", &owner)
            .await
            .status,
        404
    );
    assert_eq!(send(&running, RECENT, &guest).await.status, 403);
    assert_eq!(
        running
            .call("POST", RECENT, "{}", &[("cookie", &owner)])
            .await
            .status,
        403
    );
    running.stop().await;
}

#[tokio::test]
async fn preview_requires_the_same_origin_owner_and_a_bounded_source_input() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let valid = r#"{"employeeId":"casey","sessionId":"11111111-1111-4111-8111-111111111111"}"#;
    let headers = |cookie| {
        [
            ("origin", origin.as_str()),
            ("cookie", cookie),
            ("content-type", "application/json"),
        ]
    };
    assert_eq!(
        running
            .call("POST", PREVIEW, valid, &headers(&guest))
            .await
            .status,
        403
    );
    assert_eq!(
        running
            .call(
                "POST",
                PREVIEW,
                valid,
                &[("cookie", &owner), ("content-type", "application/json")]
            )
            .await
            .status,
        403
    );
    let injected = r#"{"employeeId":"casey","sessionId":"../../different","force":true}"#;
    assert_eq!(
        running
            .call("POST", PREVIEW, injected, &headers(&owner))
            .await
            .status,
        400
    );
    let bad_target = r#"{"employeeId":"casey","sessionId":"old","toAccount":"../another"}"#;
    assert_eq!(
        running
            .call("POST", PREVIEW, bad_target, &headers(&owner))
            .await
            .status,
        400
    );
    assert_eq!(
        running
            .call("POST", PREVIEW, valid, &headers(&owner))
            .await
            .status,
        503
    );
    running.stop().await;
}

#[tokio::test]
async fn owner_abandons_a_cold_docker_move_and_replays_the_same_receipt_after_restart() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    data.write("plan-moves.json", json!([held_move()]));
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    assert_eq!(abandon(&running, &guest, "casey").await.status, 403);
    assert_eq!(abandon(&running, &owner, "someone-else").await.status, 404);
    assert_eq!(
        running
            .call("POST", ABANDON, "{}", &[("cookie", &owner)])
            .await
            .status,
        403
    );
    assert_eq!(
        running
            .call(
                "POST",
                ABANDON,
                "{}",
                &[
                    ("origin", &origin),
                    ("cookie", &owner),
                    ("x-reverie-parent-session", "synthetic")
                ]
            )
            .await
            .status,
        403
    );
    let before = send(&running, "/api/plans/moves/held/status", &owner).await;
    assert_eq!(before.json["data"]["allowedActions"], json!(["abandon"]));
    let closed = abandon(&running, &owner, "casey").await;
    assert_eq!(closed.status, 200, "{}", closed.json);
    assert_eq!(closed.json["data"]["phase"], "failed");
    assert_eq!(
        closed.json["data"]["dockerAbandonment"]["reason"],
        "owner-abandoned"
    );
    assert_eq!(closed.json["allowedActions"], json!(["rebuild"]));
    assert!(closed.json["data"].get("dockerReplacement").is_none());
    running.stop().await;

    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let replayed = abandon(&running, &owner, "casey").await;
    assert_eq!(replayed.status, 200, "{}", replayed.json);
    assert_eq!(replayed.json, closed.json);
    let status = send(&running, "/api/plans/moves/held/status", &owner).await;
    assert_eq!(
        status.json["data"]["dockerAbandonment"],
        replayed.json["data"]["dockerAbandonment"]
    );
    running.stop().await;
}

const ABANDON: &str = "/api/plans/moves/held/abandon";

async fn abandon(running: &Running, owner: &str, employee: &str) -> Reply {
    let origin = format!("http://{}", running.authority);
    running
        .call(
            "POST",
            ABANDON,
            &json!({"employeeId": employee}).to_string(),
            &[
                ("origin", &origin),
                ("cookie", owner),
                ("content-type", "application/json"),
            ],
        )
        .await
}

fn held_move() -> Value {
    let mut held = record("held", "starting");
    held["newSession"] = json!("after");
    held["dockerReplacement"] = json!({
        "version": 1, "purpose": "docker-plan-replacement-v1",
        "epoch": "11111111-1111-4111-8111-111111111111",
        "seed": {
            "moveId": "held", "requestDigest": "private digest",
            "source": {"record":{"employeeId":"casey"},"binding":{"sessionId":"before","containerId":"a".repeat(64)}},
            "target": {"sessionId":"after","accountId":"second"}
        }
    });
    held
}
