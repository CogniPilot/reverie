use super::{PASSWORD, Running, read, seed_with_history};
use serde_json::json;

#[tokio::test]
async fn the_owner_lists_retired_sessions_newest_first_with_what_can_be_restored() {
    let fixture = seed_with_history(false);
    std::fs::write(
        fixture.0.join("chatrooms.json.retired.json"),
        json!([
            {"sessionId":"old-a","name":"Ada","successorId":"new-a","at":10,
             "rooms":[{"roomId":"general","roomName":"General","member":{"sessionId":"old-a"}}]},
            {"sessionId":"old-b","name":"Bo","successorId":"new-b","at":20,"rooms":[]}
        ])
        .to_string(),
    )
    .unwrap();
    std::fs::set_permissions(
        fixture.0.join("chatrooms.json.retired.json"),
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    std::fs::write(
        fixture.0.join("state.json"),
        json!({"sessions":{"old-a":{"id":"old-a"}}}).to_string(),
    )
    .unwrap();
    std::fs::set_permissions(
        fixture.0.join("state.json"),
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let listed = read(&office, "/api/chatrooms/retired", &owner).await;
    assert_eq!(listed.status, 200, "{}", listed.json);
    assert_eq!(
        listed.json["data"]["retired"],
        json!([
            {"sessionId":"old-b","name":"Bo","successorId":"new-b","at":20.0,"rooms":[],"restorable":false},
            {"sessionId":"old-a","name":"Ada","successorId":"new-a","at":10.0,
             "rooms":[{"id":"general","name":"General"}],"restorable":true}
        ])
    );
    let refused = read(&office, "/api/chatrooms/retired", &guest).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    office.stop().await;
}
