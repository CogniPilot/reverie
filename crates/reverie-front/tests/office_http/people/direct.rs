use super::{PASSWORD, ROOMS, Running, mutate, read, seed_with_history};
use reverie_store::chat_database::{
    Store,
    office_rooms::{Audience, history},
    rebuild_from_archive,
};
use serde_json::json;

const CLEAR: &str = "/api/chatrooms/dm/clear-history";
const POST: &str = "/api/chatrooms/dm/messages";
const DETAIL: &str = "/api/office/rooms/dm";

#[tokio::test]
async fn clearing_a_direct_view_keeps_messages_through_restart_and_archive_rebuild() {
    let fixture = seed_with_history(true);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let before = mutate(
        &office,
        "POST",
        POST,
        &owner,
        json!({"text":"Archive this"}),
    )
    .await;
    assert_eq!(before.status, 200, "{}", before.json);
    let old = before.json["data"]["message"].clone();
    assert_clear_permissions(&office, &owner, &guest).await;

    let cleared = office
        .call(
            "POST",
            CLEAR,
            "",
            &[
                ("cookie", &owner),
                ("origin", &format!("http://{}", office.authority)),
            ],
        )
        .await;
    assert_eq!(cleared.status, 200, "{}", cleared.json);
    assert_eq!(cleared.json["data"]["historyAfter"], old["at"]);
    assert_eq!(cleared.json["data"]["historyViewerId"], "owner");
    assert_eq!(
        read(&office, DETAIL, &owner).await.json["data"]["messages"],
        json!([])
    );
    let reply = mutate(
        &office,
        "POST",
        POST,
        &owner,
        json!({
            "text":"Hidden reply", "replyTo":old["id"],
        }),
    )
    .await;
    assert_eq!(reply.status, 400);
    let fresh = mutate(
        &office,
        "POST",
        POST,
        &owner,
        json!({"text":"After the clear"}),
    )
    .await;
    assert_eq!(fresh.status, 200, "{}", fresh.json);
    let fresh_id = &fresh.json["data"]["message"]["id"];
    office.stop().await;

    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let page = read(&office, DETAIL, &owner).await;
    assert_eq!(page.json["data"]["historyAfter"], old["at"]);
    assert_eq!(page.json["data"]["messages"].as_array().unwrap().len(), 1);
    assert_eq!(page.json["data"]["messages"][0]["id"], *fresh_id);
    office.stop().await;

    let root = fixture.0.join("rebuilt");
    std::fs::create_dir(&root).unwrap();
    let db = root.join("chat.db");
    rebuild_from_archive(&fixture.0.join("chat-archive"), &db).unwrap();
    assert_eq!(Store::open(&db).unwrap().counts().unwrap().messages, 2);
    let view = history(&root, "dm", Audience::PrimaryOwner)
        .unwrap()
        .unwrap();
    assert_eq!(view.history_after, old["at"].as_i64());
    assert_eq!(view.messages.len(), 1);
}

async fn assert_clear_permissions(office: &Running, owner: &str, guest: &str) {
    for (path, cookie, body, status) in [
        (CLEAR, guest, json!({}), 403),
        (
            "/api/chatrooms/general/clear-history",
            owner,
            json!({}),
            403,
        ),
        ("/api/chatrooms/agents/clear-history", owner, json!({}), 404),
        (CLEAR, owner, json!({"historyAfter":0}), 400),
        (CLEAR, owner, json!([]), 400),
    ] {
        let rejected = mutate(office, "POST", path, cookie, body).await;
        assert_eq!(rejected.status, status, "{}", rejected.json);
    }
    let forged = office
        .call(
            "POST",
            CLEAR,
            "{}",
            &[
                ("cookie", owner),
                ("origin", &format!("http://{}", office.authority)),
                ("content-type", "application/json"),
                ("x-reverie-parent-session", "employee"),
            ],
        )
        .await;
    assert_eq!(forged.status, 403);
}

#[tokio::test]
async fn native_personal_conversations_preserve_cleared_history_and_recheck_membership() {
    let data = seed_with_history(true);
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    assert_eq!(
        read(&running, ROOMS, &owner).await.json["data"]["rooms"][2],
        json!({"id":"dm","name":"Peer","topic":"","kind":"dm"})
    );
    assert_eq!(
        read(&running, "/api/office/rooms/agents", &owner)
            .await
            .status,
        404
    );
    assert_eq!(
        read(&running, "/api/office/rooms/dm", &guest).await.status,
        404
    );
    let detail = read(&running, "/api/office/rooms/dm", &owner).await;
    assert_eq!(detail.status, 200, "{}", detail.json);
    assert_eq!(detail.json["data"]["people"], json!([]));
    assert_eq!(detail.json["data"]["agents"], json!([{"name":"Peer"}]));
    assert_eq!(detail.json["data"]["messages"].as_array().unwrap().len(), 1);
    assert_eq!(detail.json["data"]["messages"][0]["id"], "visible");
    for (id, cookie, body, status) in [
        (
            "agents",
            &owner,
            json!({"text":"outside participants"}),
            404,
        ),
        ("dm", &guest, json!({"text":"stale grant"}), 404),
        (
            "dm",
            &owner,
            json!({"text":"hidden target","replyTo":"cleared"}),
            400,
        ),
        (
            "dm",
            &owner,
            json!({"text":"cross-room target","replyTo":"first"}),
            400,
        ),
        ("departed", &owner, json!({"text":"partner left"}), 400),
        (
            "dm",
            &owner,
            json!({"text":"outside participants","to":["private"]}),
            400,
        ),
    ] {
        let path = format!("/api/chatrooms/{id}/messages");
        let result = mutate(&running, "POST", &path, cookie, body).await;
        assert_eq!(result.status, status, "{}", result.json);
    }
    let posted = mutate(
        &running,
        "POST",
        "/api/chatrooms/dm/messages",
        &owner,
        json!({"text":"Native direct reply","replyTo":"visible","to":["employee"]}),
    )
    .await;
    assert_eq!(posted.status, 200, "{}", posted.json);
    assert_eq!(
        posted.json["data"]["message"]["from"]["mark"],
        "owner_typed"
    );
    assert_eq!(posted.json["data"]["message"]["replyTo"], "visible");
    assert_eq!(posted.json["data"]["message"]["to"], json!(["employee"]));
    let id = posted.json["data"]["message"]["id"].clone();
    running.stop().await;

    let restarted = Running::start(&data.0).await;
    let owner = restarted.login("owner", PASSWORD).await.cookie();
    let page = read(&restarted, "/api/office/rooms/dm", &owner).await;
    assert_eq!(page.json["data"]["messages"].as_array().unwrap().len(), 2);
    assert_eq!(page.json["data"]["messages"][1]["id"], id);
    restarted.stop().await;
}
