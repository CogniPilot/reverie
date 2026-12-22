use super::{Fixture, INVITED, Running, Writer, account, audit, fs, json, seed};
use reverie_contracts::board_state::import::PATH;
use serde_json::Value;

#[tokio::test]
async fn standalone_import_previews_and_reimports_the_existing_board_format() {
    let data = Fixture::new();
    seed(&data);
    data.write(
        "company.json",
        json!({
            "settings":[{"timeZone":"America/New_York"}],
            "employees":[{"id":"employee-casey","name":"Casey"}]
        }),
    );
    let board_file = data.0.join("board.json");
    let original = fs::read(&board_file).unwrap();
    let office = Running::start(&data.0).await;
    let owner = Writer::login(&office, "owner").await;
    let mut input = import_request();
    input["dryRun"] = json!(true);
    input["ifRev"] = json!(0);
    let preview = owner.send("POST", PATH, input.clone()).await;
    assert_eq!(preview.status, 200, "{}", preview.json);
    assert_eq!(preview.json["data"]["rev"], 7);
    assert_eq!(preview.json["data"]["dryRun"], true);
    assert_eq!(preview.json["data"]["item"]["issues"], 1);
    assert_eq!(fs::read(&board_file).unwrap(), original);
    assert!(!data.0.join(super::AUDIT).exists());
    assert!(!data.0.join(".board.json.lock").exists());

    input["dryRun"] = json!(false);
    assert_eq!(owner.send("POST", PATH, input.clone()).await.status, 409);
    input["ifRev"] = json!(7);
    let receipt = owner.save("POST", PATH, input.clone(), 8).await;
    assert_eq!(receipt, preview.json["data"]["item"]);
    input["ifRev"] = json!(8);
    owner.save("POST", PATH, input, 9).await;
    office.stop().await;

    let restored = Running::start(&data.0).await;
    let reader = Writer::login(&restored, "owner").await;
    let reply = restored
        .call("GET", "/api/board/issues", "", &reader.headers())
        .await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    assert_eq!(reply.json["data"]["rev"], 9);
    let rows = reply.json["data"]["issues"].as_array().unwrap();
    let imports: Vec<_> = rows
        .iter()
        .filter(|item| item["title"] == "Imported work")
        .collect();
    assert_eq!(imports.len(), 1);
    assert_eq!(imports[0]["owner"], "employee-casey");
    assert_eq!(imports[0]["start"], 1_793_511_000_000_u64);
    let audited = audit(&data);
    assert_eq!(audited.len(), 2);
    assert_eq!(audited[0]["action"], "board-import");
    assert_eq!(audited[1]["issues"], 1);
    restored.stop().await;
}

#[tokio::test]
async fn standalone_import_keeps_an_owner_boundary_and_checks_the_decision_gate_in_previews() {
    let data = Fixture::new();
    seed(&data);
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("limited", 1),
    );
    data.roster(false);
    let original = fs::read(data.0.join("board.json")).unwrap();
    let office = Running::start(&data.0).await;
    let owner = Writer::login(&office, "owner").await;
    let limited = Writer::login(&office, "limited").await;
    assert_eq!(
        limited.send("POST", PATH, import_request()).await.status,
        403
    );
    let gated = owner
        .send(
            "POST",
            PATH,
            json!({
                "dryRun":true,
                "content":{"decisions":[{"id":"hold","text":"Ship?","options":["Yes","No"]}]},
            }),
        )
        .await;
    assert_eq!(gated.status, 503);
    assert_eq!(fs::read(data.0.join("board.json")).unwrap(), original);
    assert!(!data.0.join(super::AUDIT).exists());
    office.stop().await;
}

fn import_request() -> Value {
    json!({
        "schedule":{"today":{"date":"2026-11-01","rows":[{"who":" Casey ","blocks":[[1.5,2,"Imported work","now"]]}]}},
        "content":{"wins":[{"at":"2026-11-01","who":"Casey","text":"Import survived"}]}
    })
}
