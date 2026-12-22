use super::{Fixture, INVITED, PASSWORD, Running, account, fs, json, seed, waiting::seed_polls};
use reverie_contracts::board_view::{CAPABILITIES_PATH, PATH};
use serde_json::Value;

#[tokio::test]
async fn native_board_reads_and_refreshes_the_committed_owner_view() {
    let data = Fixture::new();
    seed(&data);
    seed_polls(&data);
    write_company(&data, "Casey & Li");
    seed_notes(&data);
    let bytes = fs::read(data.0.join("board.json")).unwrap();
    let running = Running::start(&data.0).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let headers = [("cookie", cookie.as_str())];
    let response = running.call("GET", PATH, "", &headers).await;
    assert_eq!(response.status, 200, "{}", response.json);
    assert_eq!(response.headers["cache-control"], "no-store");
    let board = &response.json["data"];
    assert_eq!(board["timeZone"], "America/New_York");
    assert_eq!(board["ownerName"], "Board owner");
    assert_eq!(board["ownerIds"]["i:one"], "employee-casey");
    assert_eq!(board["agents"]["employee-casey"]["focus"], "Review release");
    assert_eq!(board["roster"][0]["coordinator"], true);
    assert_eq!(board["roster"][0]["onVacation"], true);
    assert!(board["roster"][0].get("runtimeRecipe").is_none());
    assert_eq!(board["roster"][1]["coordinator"], false);
    assert_eq!(board["roster"].as_array().unwrap().len(), 2);
    assert_eq!(board["capabilities"]["identity"]["name"], "Board owner");
    assert!(board["capabilities"].get("officeUpdate").is_none());
    assert!(board.get("stateKey").is_none());
    assert_eq!(board["pins"].as_array().unwrap().len(), 1);
    assert_eq!(board["pins"][0]["messageId"], "live");
    assert_eq!(board["polls"][1]["summary"], "Ship the release?");

    let response = running
        .call("GET", &format!("{PATH}?known="), "", &headers)
        .await;
    let current = &response.json["data"];
    let key = current["stateKey"].as_str().unwrap();
    assert!(current["decisionKeys"]["d-ship"].is_string());
    let refresh = format!("{PATH}?known={key}");
    let same = running.call("GET", &refresh, "", &headers).await;
    let next = &same.json["data"];
    assert_eq!(next["unchanged"], true);
    assert_eq!(next["pins"], board["pins"]);
    assert_eq!(next["pollNotes"], board["pollNotes"]);
    assert!(next.get("issues").is_none());
    assert!(next.get("decisionKeys").is_none());

    write_company(&data, "Casey changed");
    let changed = running.call("GET", &refresh, "", &headers).await;
    let changed = &changed.json["data"];
    assert_ne!(changed["stateKey"], key);
    assert_eq!(changed["roster"][0]["name"], "Casey changed");
    assert_eq!(changed["issues"], board["issues"]);
    assert_eq!(fs::read(data.0.join("board.json")).unwrap(), bytes);
    assert!(!data.0.join(".board.json.lock").exists());
    running.stop().await;
}

#[tokio::test]
async fn native_full_board_refuses_limited_sessions_bad_keys_and_unreadable_storage() {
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
    assert_eq!(running.call("GET", PATH, "", &[]).await.status, 401);
    assert_eq!(
        running
            .call("GET", PATH, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    let headers = [("cookie", owner.as_str())];
    for query in [
        "known=x&known=y".to_owned(),
        format!("known={}", "x".repeat(81)),
    ] {
        assert_eq!(
            running
                .call("GET", &format!("{PATH}?{query}"), "", &headers)
                .await
                .status,
            400
        );
    }
    fs::write(data.0.join("board.json"), b"{bad board").unwrap();
    assert_eq!(running.call("GET", PATH, "", &headers).await.status, 503);
    let capabilities = running.call("GET", CAPABILITIES_PATH, "", &headers).await;
    assert_eq!(capabilities.status, 200, "{}", capabilities.json);
    assert_eq!(
        capabilities.json["data"]["capabilities"]["board"]["manageBoard"],
        true
    );
    assert_eq!(fs::read(data.0.join("board.json")).unwrap(), b"{bad board");
    running.stop().await;
}

fn write_company(data: &Fixture, name: &str) {
    data.write("company.json", json!({
        "settings":[{"owner":"foreign","ownerName":"Other"},{"ownerName":"Board owner","timeZone":"America/New_York"}],
        "employees":[
            {"id":"employee-casey","name":name,"sessionId":"session-casey","position":"Review","onVacation":true,"runtimeRecipe":{"private":"sentinel"}},
            {"id":"employee-guest","name":"Guest","sessionId":"session-guest"},
            {"id":"employee-foreign","name":"Foreign","owner":"foreign"}
        ]
    }));
}

fn seed_notes(data: &Fixture) {
    let mut board: Value =
        serde_json::from_slice(&fs::read(data.0.join("board.json")).unwrap()).unwrap();
    board["agents"]["employee-casey"] =
        json!({"focus":"Review release","updatedAt":1,"updatedBy":"owner"});
    board["decisions"] = json!([{"id":"d-ship","text":"Ship?","at":1}]);
    board["pollNotes"] =
        json!({"office:live":{"summary":"Ship the release?","updatedAt":1,"updatedBy":"owner"}});
    data.write("board.json", board);
}
