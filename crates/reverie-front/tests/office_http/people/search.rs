use super::{PASSWORD, Running, read, seed_with_history};

#[tokio::test]
async fn the_primary_owner_searches_channels_and_pages_by_cursor() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let found = read(&office, "/api/chatrooms/search?q=visible", &owner).await;
    assert_eq!(found.status, 200, "{}", found.json);
    let data = &found.json["data"];
    assert_eq!(data["order"], "newest", "{data}");
    assert_eq!(data["timeZone"], "UTC", "{data}");
    let hits = data["hits"].as_array().unwrap();
    assert!(
        hits.iter()
            .any(|hit| hit["id"] == "first" && hit["roomName"].is_string()),
        "{data}"
    );
    let scoped = read(
        &office,
        "/api/chatrooms/search?q=visible&roomId=general",
        &owner,
    )
    .await;
    assert_eq!(scoped.status, 200, "{}", scoped.json);
    assert!(
        scoped.json["data"]["hits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|hit| hit["roomId"] == "general")
    );
    for (path, status) in [
        ("/api/chatrooms/search?q=visible", 403),
        ("/api/chatrooms/search", 400),
        ("/api/chatrooms/search?q=a&extra=1", 400),
        ("/api/chatrooms/search?q=a&q=b", 400),
        ("/api/chatrooms/search?q=a&before=%7Bbad", 400),
        ("/api/chatrooms/search?q=a&roomId=nowhere", 404),
    ] {
        let cookie = if status == 403 { &guest } else { &owner };
        let reply = read(&office, path, cookie).await;
        assert_eq!(reply.status, status, "{path}: {}", reply.json);
    }
    office.stop().await;
}
