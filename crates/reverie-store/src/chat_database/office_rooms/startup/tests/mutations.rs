use super::*;
use crate::employee_journal::{AgentReply, Error, Journal, JournalWriteKind};
use std::time::Duration;

fn save(
    fixture: &Fixture,
    turn: &str,
    current: impl FnOnce() -> bool,
) -> Result<AgentReply, Error> {
    let body = json!({"roomId":"joined","turnId":turn,"draft":{
        "tags":["decision"],"text":"Use the fixture token","sources":[
            {"roomId":"joined","id":turn,"quote":"fixture token"}
        ]
    }});
    JournalWriteKind::Save
        .decode(&body.to_string())
        .ok()
        .unwrap()
        .apply(&fixture.0, &caller(), 25, current)
}

fn receipt(fixture: &Fixture, turn: &str) -> Json {
    let reply = Journal::agent_receipt(
        &fixture.0.join("employee-journal.db"),
        &caller(),
        turn.into(),
        25,
    )
    .unwrap();
    let json: Json = serde_json::from_str(&reply.body).unwrap();
    json["data"].clone()
}

#[test]
fn journal_save_rolls_back_on_revocation_and_fences_the_cited_room() {
    let fixture = Fixture::new();
    let chat = Store::open(&fixture.0.join("chat.db")).unwrap();
    chat.db.busy_timeout(Duration::ZERO).unwrap();
    room(&chat, "joined", json!({}));
    message(
        &chat,
        "joined",
        "request",
        20.,
        json!({"text":"Remember this: use the fixture token"}),
    );
    let refused = save(&fixture, "request", || {
        let error = chat
            .db
            .execute("UPDATE rooms SET data=data WHERE id='joined'", [])
            .unwrap_err();
        assert_eq!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
        false
    });
    assert!(matches!(refused, Err(Error::AuthorityChanged)));
    let before = receipt(&fixture, "request");
    assert_eq!(before["status"], "not_found");
    assert_eq!(before["attempts"], json!([]));
    let first = save(&fixture, "request", || true).unwrap();
    let repeated = save(&fixture, "request", || true).unwrap();
    assert_eq!((first.status, repeated.status), (200, 200));
    let first: Json = serde_json::from_str(&first.body).unwrap();
    let repeated: Json = serde_json::from_str(&repeated.body).unwrap();
    assert_eq!(first["data"]["entryId"], repeated["data"]["entryId"]);
    assert_eq!(repeated["data"]["replayed"], true);
    assert_eq!(receipt(&fixture, "request")["status"], "committed");
}

#[test]
fn journal_save_recognizes_its_own_unstamped_turn_after_a_move() {
    let fixture = Fixture::new();
    let chat = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&chat, "joined", json!({}));
    message(
        &chat,
        "joined",
        "old-request",
        20.,
        json!({
            "from":{"kind":"agent","sessionId":"old-seat","name":"Casey"},
            "text":"Remember this: use the fixture token"
        }),
    );
    fixture.document(
        "chatrooms.json.retired.json",
        json!([
            {"sessionId":"old-seat","successorId":"middle-seat","rooms":["joined"]},
            {"sessionId":"middle-seat","successorId":SEAT,"rooms":["joined"]}
        ]),
    );
    let reply = save(&fixture, "old-request", || true).unwrap();
    assert_eq!(reply.status, 403);
    assert!(reply.body.contains("JOURNAL_TURN_SELF"));
    assert_eq!(receipt(&fixture, "old-request")["status"], "not_found");
}

#[test]
fn journal_import_receipts_follow_the_commit_and_make_retries_duplicates() {
    let fixture = Fixture::new();
    let body = r#"{"items":[{"scope":"private","legacyId":1,"createdAt":15,
        "kind":"reflection","importance":"important","text":"Validated import."}]}"#;
    let import = || JournalWriteKind::Import.decode(body).ok().unwrap();
    let actor = caller();
    assert!(matches!(
        import().apply(&fixture.0, &actor, 25, || false),
        Err(Error::AuthorityChanged)
    ));
    let applied = import().apply(&fixture.0, &actor, 25, || true).unwrap();
    let repeated = import().apply(&fixture.0, &actor, 25, || true).unwrap();
    let applied: Json = serde_json::from_str(&applied.body).unwrap();
    let repeated: Json = serde_json::from_str(&repeated.body).unwrap();
    assert_eq!(applied["data"]["results"][0]["status"], "imported");
    assert_eq!(applied["data"]["results"][0]["entryId"], 1);
    assert_eq!(repeated["data"]["results"][0]["status"], "duplicate");
    assert!(!fixture.0.join("chat.db").exists());
}
