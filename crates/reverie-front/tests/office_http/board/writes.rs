use super::{Fixture, INVITED, ISSUES, PASSWORD, Running, account, fs, json, seed};
use serde_json::Value;
use std::os::unix::fs::symlink;

#[path = "writes/entries.rs"]
mod entries;
#[path = "writes/import.rs"]
mod import;
#[path = "writes/notes.rs"]
mod notes;

const AUDIT: &str = "chatrooms.json.audit.jsonl";

struct Writer<'a> {
    office: &'a Running,
    origin: String,
    cookie: String,
}

impl<'a> Writer<'a> {
    async fn login(office: &'a Running, user: &str) -> Self {
        let cookie = office.login(user, PASSWORD).await.cookie();
        Self {
            office,
            origin: format!("http://{}", office.authority),
            cookie,
        }
    }

    fn headers(&self) -> [(&str, &str); 3] {
        [
            ("cookie", &self.cookie),
            ("origin", &self.origin),
            ("content-type", "application/json"),
        ]
    }

    async fn send(&self, method: &str, path: &str, body: Value) -> super::super::Reply {
        self.office
            .call(method, path, &body.to_string(), &self.headers())
            .await
    }

    async fn save(&self, method: &str, path: &str, body: Value, rev: u64) -> Value {
        let reply = self.send(method, path, body).await;
        assert_eq!(reply.status, 200, "{}", reply.json);
        assert_eq!(reply.json["data"]["rev"], rev);
        reply.json["data"]["item"].clone()
    }
}

fn audit(data: &Fixture) -> Vec<Value> {
    fs::read_to_string(data.0.join(AUDIT))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn standalone_owner_creates_edits_and_tracks_a_card_on_the_installed_store() {
    let data = Fixture::new();
    seed(&data);
    data.write(
        "company.json",
        json!({"settings":[{"ownerName":"Jane Owner"}]}),
    );
    let office = Running::start(&data.0).await;
    let writer = Writer::login(&office, "owner").await;
    let card = writer
        .save(
            "POST",
            ISSUES,
            json!({"ifRev":7,"title":" Ship it ","owner":"employee-casey","scale":"hour"}),
            8,
        )
        .await;
    let id = card["id"].as_str().unwrap();
    assert_eq!(id.len(), 10);
    assert_eq!(card["requester"], "owner");
    assert_eq!(card["title"], "Ship it");
    assert_eq!(card["status"], "todo");
    let issue_path = format!("{ISSUES}/{id}");
    let done = writer
        .save("PATCH", &issue_path, json!({"ifRev":8,"status":"done"}), 9)
        .await;
    assert!(done["doneAt"].as_u64().is_some());
    let path = format!("{issue_path}/track");
    let head = "a".repeat(40);
    let digest = "b".repeat(64);
    writer
        .save("POST", &path, json!({"ifRev":9,"op":"head","sha":head}), 10)
        .await;
    writer.save("POST", &path, json!({"ifRev":10,"op":"review","head":head,"kind":"text","verdict":"GO","bodySha256":digest}), 11).await;
    let tracked = writer
        .save(
            "POST",
            &path,
            json!({"ifRev":11,"op":"applied","head":head,"bodySha256":digest}),
            12,
        )
        .await;
    assert_eq!(tracked["track"]["reviews"][0]["by"], "Jane Owner");
    assert_eq!(tracked["track"]["applied"][0]["approved"], true);
    let rows = audit(&data);
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["action"], "board-issue-add");
    assert_eq!(rows[0]["status"], "todo");
    assert_eq!(rows[1]["action"], "board-issue-update");
    assert_eq!(rows[4]["action"], "board-issue-track");
    assert_eq!(rows[4]["op"], "applied");
    assert!(
        rows.iter()
            .all(|row| row["id"] == id && row["by"] == "owner" && row.get("ifRev").is_none())
    );
    office.stop().await;

    let restarted = Running::start(&data.0).await;
    let writer = Writer::login(&restarted, "owner").await;
    let exact = writer.send("GET", &issue_path, Value::Null).await;
    assert_eq!(exact.json["data"], json!({"rev":12,"item":tracked}));
    restarted.stop().await;
}

#[tokio::test]
async fn standalone_board_refuses_wrong_credentials_input_and_revision_before_audit() {
    let data = Fixture::new();
    seed(&data);
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("limited", 1),
    );
    data.roster(false);
    let office = Running::start(&data.0).await;
    let owner = Writer::login(&office, "owner").await;
    let guest = Writer::login(&office, "limited").await;
    let card = r#"{"title":"Test"}"#;
    let missing_origin = [
        ("cookie", owner.cookie.as_str()),
        ("content-type", "application/json"),
    ];
    assert_eq!(
        office
            .call("POST", ISSUES, card, &missing_origin)
            .await
            .status,
        403
    );
    let anonymous = [
        ("origin", owner.origin.as_str()),
        ("content-type", "application/json"),
    ];
    assert_eq!(
        office.call("POST", ISSUES, card, &anonymous).await.status,
        401
    );
    assert_eq!(
        guest
            .send("POST", ISSUES, json!({"title":"Foreign"}))
            .await
            .status,
        403
    );

    let original = fs::read(data.0.join("board.json")).unwrap();
    let url = format!("{ISSUES}/i%3Aone");
    for (input, status) in [
        (json!({"ifRev":6,"title":"Old tab"}), 409),
        (json!({"ifRev":7,"status":"blocked"}), 400),
        (json!({"ifRev":7,"milestoneId":"m-missing"}), 400),
        (json!({"ifRev":7,"requester":"forged"}), 400),
    ] {
        assert_eq!(owner.send("PATCH", &url, input).await.status, status);
    }
    assert_eq!(fs::read(data.0.join("board.json")).unwrap(), original);
    assert!(!data.0.join(AUDIT).exists());
    office.stop().await;
}

#[tokio::test]
async fn standalone_board_preserves_the_document_when_audit_fails_and_serializes_retries() {
    let data = Fixture::new();
    seed(&data);
    let target = data.0.join("unrelated.json");
    fs::write(&target, b"unchanged\n").unwrap();
    symlink(&target, data.0.join(AUDIT)).unwrap();
    let before = fs::read(data.0.join("board.json")).unwrap();
    let office = Running::start(&data.0).await;
    let writer = Writer::login(&office, "owner").await;
    let path = format!("{ISSUES}/i%3Aone");
    let failure = writer
        .send("PATCH", &path, json!({"ifRev":7,"title":"Failed audit"}))
        .await;
    assert_eq!(failure.status, 500);
    assert_eq!(fs::read(data.0.join("board.json")).unwrap(), before);
    assert_eq!(fs::read(target).unwrap(), b"unchanged\n");
    fs::remove_file(data.0.join(AUDIT)).unwrap();
    let (first, second) = tokio::join!(
        writer.send("PATCH", &path, json!({"ifRev":7,"title":"First"})),
        writer.send("PATCH", &path, json!({"ifRev":7,"title":"Second"})),
    );
    let mut statuses = [first.status, second.status];
    statuses.sort();
    assert_eq!(statuses[0], 200, "{} / {}", first.json, second.json);
    assert!(
        matches!(statuses[1], 409 | 429 | 503),
        "{} / {}",
        first.json,
        second.json
    );
    let refused = if first.status == 200 { second } else { first };
    if refused.status == 503 {
        assert_eq!(
            refused.json["error"],
            "Office authentication is unavailable"
        );
    }
    assert_eq!(audit(&data).len(), 1);
    let stale = writer
        .send("PATCH", &path, json!({"ifRev":7,"title":"Retry"}))
        .await;
    assert_eq!(stale.status, 409);
    assert_eq!(audit(&data).len(), 1);
    office.stop().await;
}
