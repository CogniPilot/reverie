use super::{GENERAL_POST, PASSWORD, Running, mutate, seed_with_history};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

const QUEUE: &str = "chat-hook-queue.json";

fn path(id: &str, action: &str) -> String {
    format!("{GENERAL_POST}/{id}/{action}")
}

#[tokio::test]
async fn car_mode_reports_come_only_from_the_owners_page_and_tell_only_an_open_seat() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let report = json!({"outcome":"not-played","reason":"other-room"});
    let refused = mutate(
        &office,
        "POST",
        &path("first", "playback"),
        &guest,
        report.clone(),
    )
    .await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    assert_eq!(
        refused.json["error"],
        "Only the user's page reports playback"
    );
    for (id, body, status) in [
        ("absent", report.clone(), 404),
        ("first", json!({}), 400),
        (
            "first",
            json!({"outcome":"played","reason":"other-room"}),
            400,
        ),
        (
            "first",
            json!({"outcome":"interrupted","reason":"stopped","extra":1}),
            400,
        ),
    ] {
        let reply = mutate(&office, "POST", &path(id, "playback"), &owner, body).await;
        assert_eq!(reply.status, status, "{id}: {}", reply.json);
    }
    // The author's session is not open here, and the owner's own deleted message has no agent to tell.
    for id in ["first", "deleted"] {
        let reply = mutate(
            &office,
            "POST",
            &path(id, "playback"),
            &owner,
            report.clone(),
        )
        .await;
        assert_eq!(reply.status, 200, "{id}: {}", reply.json);
        assert_eq!(reply.json["data"], json!({"told":false}), "{id}");
    }
    assert!(!fixture.0.join(QUEUE).exists());
    office.stop().await;
}

#[tokio::test]
async fn the_owners_vote_and_close_wait_for_the_polls_author_in_a_private_queue() {
    let fixture = seed_with_history(false);
    let poll = json!({
        "id":"poll-1", "roomId":"general", "at":150, "text":"Ship Friday?", "to":"all",
        "from":{"kind":"agent","name":"Agent Name","sessionId":"private"},
        "poll":{"question":"Ship Friday?","options":[{"id":"o1","label":"Yes"},{"id":"o2","label":"No"}],"votes":{}},
    });
    rusqlite::Connection::open(fixture.0.join("chat.db"))
        .unwrap()
        .execute(
            "INSERT INTO messages VALUES ('general', 'poll-1', 150, ?1)",
            [poll.to_string()],
        )
        .unwrap();
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let voted = mutate(
        &office,
        "POST",
        &path("poll-1", "poll/vote"),
        &owner,
        json!({"options":["Yes"]}),
    )
    .await;
    assert_eq!(voted.status, 200, "{}", voted.json);
    let closed = mutate(
        &office,
        "POST",
        &path("poll-1", "poll/close"),
        &owner,
        json!({}),
    )
    .await;
    assert_eq!(closed.status, 200, "{}", closed.json);
    office.stop().await;
    let file = fixture.0.join(QUEUE);
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let stored: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(stored["schema"], 1);
    assert!(stored.get("ownerVotes").is_none(), "{stored}");
    let queue = stored["sessions"]["private"]["queue"].as_array().unwrap();
    let texts: Vec<&str> = queue
        .iter()
        .map(|entry| entry["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "USER voted \"Yes\" on poll \"Ship Friday?\"",
            "USER closed poll \"Ship Friday?\" (results: \"Yes\": 1, \"No\": 0)",
        ]
    );
    for entry in queue {
        assert_eq!(entry["roomId"], "general");
        assert_eq!(entry["roomName"], "General");
        assert_eq!(entry["messageId"], "poll-1");
        assert_eq!(entry["notice"], true);
        assert_eq!(entry["noticeId"].as_str().unwrap().len(), 36);
    }
}
