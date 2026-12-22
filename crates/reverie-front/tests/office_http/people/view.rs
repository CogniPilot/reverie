use super::{PASSWORD, Reply, Running, mutate, read, seed, seed_with_history};
use serde_json::{Value, json};

const LIST: &str = "/api/chatrooms";
const PRIMARY_ONLY: &str = "This Office shows the chat app's rooms to the primary owner only";

fn data(reply: &Reply) -> &Value {
    assert_eq!(reply.status, 200, "{}", reply.json);
    assert_eq!(reply.json["success"], true);
    &reply.json["data"]
}

fn refused(reply: &Reply, status: u16, code: &str, error: &str) {
    assert_eq!(reply.status, status, "{}", reply.json);
    assert_eq!(
        reply.json,
        json!({"success":false,"error":error,"errorCode":code})
    );
}

fn ids(messages: &Value) -> Vec<&str> {
    messages
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect()
}

fn general() -> Value {
    json!({
        "id":"general","name":"General","createdAt":100,
        "members":[{"sessionId":"private","lastName":"Agent Name","goal":"private goal",
            "name":"Agent Name","alertMode":{"source":"default","mode":"ring"},"hue":116}],
        "messages":[
            {"id":"first","roomId":"general","at":8,"text":"Visible message",
             "from":{"kind":"agent","name":"Agent Name","sessionId":"private","employeeId":"secret"},
             "attachments":[{"path":"secret"}],"replyTo":"private",
             "pinned":{"kind":"user","by":"Owner","at":17}},
            {"id":"deleted","roomId":"general","at":9,"text":"Private deleted text",
             "from":{"kind":"user","name":"Owner","humanId":"owner","mark":"owner_typed"},
             "deleted":{"at":10}},
        ],
        "messageCount":2,"lastMessageAt":9,"topic":"Welcome","visibility":"private",
        "userReadAt":0,"unread":1,"mentions":0,
    })
}

#[tokio::test]
async fn the_chat_app_lists_this_offices_rooms_with_their_newest_message() {
    let fixture = seed_with_history(true);
    fixture.write("company.json", json!({"settings":[{"ownerName":" Pat "}]}));
    fixture.write(
        "chatrooms.json.retired.json",
        json!([
            {"sessionId":"old-1","name":"Old","successorId":"private","at":5,"rooms":[]},
            {"sessionId":"old-2","name":"Older","successorId":"old-1","at":9,"rooms":[]},
            {"sessionId":"other-1","name":"Other","successorId":"x","at":7,"owner":"other","rooms":[]},
        ]),
    );
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let reply = read(&office, LIST, &owner).await;
    let listing = data(&reply);
    assert_eq!(listing["self"], Value::Null);
    assert_eq!(
        listing["features"],
        json!({
            "search":true,"pollingModes":[],"unread":true,"dms":true,"placement":true,
            "replies":true,"deletes":true,"reports":true,"topics":true,"edits":true,
            "pins":true,"order":true,"notify":true,"replace":false,
        })
    );
    assert_eq!(listing["ownerNames"], json!(["Pat"]));
    assert_eq!(listing["retired"], json!(["old-2", "old-1"]));
    let rooms = listing["rooms"].as_array().unwrap();
    let listed: Vec<_> = rooms
        .iter()
        .map(|room| room["id"].as_str().unwrap())
        .collect();
    // In creation order. Another console owner's room is not this Office's.
    assert_eq!(
        listed,
        ["general", "later", "archived", "dm", "agents", "departed"]
    );
    let mut expected = general();
    let fields = expected.as_object_mut().unwrap();
    let mut messages = fields.remove("messages").unwrap();
    fields.insert("lastMessage".into(), messages[1].take());
    assert_eq!(rooms[0], expected);
    assert_eq!(rooms[1]["lastMessage"], Value::Null);
    assert_eq!(rooms[1]["messageCount"], 0);
    assert_eq!(rooms[2]["archivedAt"], 42);
    // The owner's conversation shows and counts what came after its cleared history.
    let direct = &rooms[3];
    assert_eq!(direct["lastMessage"]["id"], "visible");
    assert_eq!(direct["messageCount"], 1);
    assert_eq!([&direct["unread"], &direct["mentions"]], [1, 1]);
    assert_eq!(direct["historyAfter"], 8);
    assert_eq!([&rooms[4]["unread"], &rooms[4]["mentions"]], [0, 0]);

    // The list follows a write at once.
    let read_all = mutate(&office, "POST", "/api/chatrooms/dm/read", &owner, json!({})).await;
    assert_eq!(read_all.status, 200, "{}", read_all.json);
    let reply = read(&office, LIST, &owner).await;
    let direct = &data(&reply)["rooms"][3];
    assert_eq!(direct["userReadAt"], 9);
    assert_eq!([&direct["unread"], &direct["mentions"]], [0, 0]);
    office.stop().await;
}

#[tokio::test]
async fn the_chat_app_opens_a_room_with_its_seats_message_tail_and_counts() {
    let fixture = seed_with_history(true);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let opened = read(&office, "/api/chatrooms/general", &owner).await;
    assert_eq!(data(&opened), &general());
    for (query, expected) in [
        ("?limit=1", vec!["deleted"]),
        ("?since=8", vec!["deleted"]),
        ("?since=9", vec![]),
        ("?since=0&limit=200", vec!["first", "deleted"]),
        // A value the console does not read as a number is left out.
        ("?since=-1&limit=many", vec!["first", "deleted"]),
        ("?limit=0", vec![]),
    ] {
        let reply = read(&office, &format!("/api/chatrooms/general{query}"), &owner).await;
        let view = data(&reply);
        assert_eq!(ids(&view["messages"]), expected, "{query}");
        assert_eq!(view["messageCount"], 2, "{query}");
    }

    let reply = read(&office, "/api/chatrooms/dm", &owner).await;
    assert_eq!(
        data(&reply),
        &json!({
            "id":"dm","name":"","createdAt":500,
            "members":[
                {"sessionId":"employee","lastName":"Peer","name":"Peer","alertMode":{"source":"default","mode":"ring"},"hue":225},
                {"sessionId":"private","lastName":"Unrelated","name":"Unrelated","alertMode":{"source":"default","mode":"ring"},"hue":116},
            ],
            "messages":[{"id":"visible","roomId":"dm","at":9,"text":"Visible direct message",
                "from":{"kind":"agent","name":"Peer","sessionId":"employee"},
                "pinned":{"kind":"user","by":"Owner","at":18}}],
            "messageCount":1,"lastMessageAt":9,"visibility":"private",
            "kind":"dm","dm":["user","employee"],"userReadAt":0,"unread":1,"mentions":1,
            "canClearHistory":true,"historyAfter":8,"historyViewerId":"owner",
        })
    );
    // A `since` behind the cleared history shows nothing older.
    let behind = read(&office, "/api/chatrooms/dm?since=0", &owner).await;
    assert_eq!(ids(&data(&behind)["messages"]), ["visible"]);

    let archived = read(&office, "/api/chatrooms/archived", &owner).await;
    assert_eq!(data(&archived)["archivedAt"], 42);
    let agents = read(&office, "/api/chatrooms/agents", &owner).await;
    let agents = data(&agents);
    assert_eq!(agents["dm"], json!(["employee", "private"]));
    assert!(agents.get("canClearHistory").is_none());
    assert_eq!(
        agents["members"],
        json!([
            {"sessionId":"employee","name":"employee","alertMode":{"source":"default","mode":"ring"},"hue":225},
            {"sessionId":"private","name":"private","alertMode":{"source":"default","mode":"ring"},"hue":116},
        ])
    );
    office.stop().await;
}

#[tokio::test]
async fn chat_app_reads_are_fenced_to_the_signed_in_primary_owner() {
    let fixture = seed();
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    for path in [LIST, "/api/chatrooms/general"] {
        let unsigned = office.call("GET", path, "", &[]).await;
        assert_eq!(unsigned.status, 401, "{path}");
        let invited = read(&office, path, &guest).await;
        refused(&invited, 403, "FORBIDDEN", PRIMARY_ONLY);
    }
    for id in ["missing", "personal"] {
        let reply = read(&office, &format!("/api/chatrooms/{id}"), &owner).await;
        refused(&reply, 404, "NOT_FOUND", &format!("No chatroom {id}"));
    }
    let unnamed = read(&office, "/api/chatrooms/%00", &owner).await;
    refused(&unnamed, 404, "NOT_FOUND", "No such chatroom");
    // The console serves these paths as something other than a room.
    let search = read(&office, "/api/chatrooms/search", &owner).await;
    assert_ne!(search.status, 200, "{}", search.json);
    assert_ne!(search.json["errorCode"], "NOT_FOUND", "{}", search.json);
    let retired = read(&office, "/api/chatrooms/retired", &owner).await;
    assert!(
        retired.json["data"]["retired"].is_array(),
        "{}",
        retired.json
    );
    // An agent's directory read and reply lookup stay with the worker routes.
    let agent = office
        .call(
            "GET",
            LIST,
            "",
            &[("cookie", &owner), ("x-reverie-parent-session", "private")],
        )
        .await;
    assert!(
        agent.json["data"].get("features").is_none(),
        "{}",
        agent.json
    );
    let lookup = read(&office, "/api/chatrooms?replyTo=first", &owner).await;
    assert!(
        lookup.json["data"].get("features").is_none(),
        "{}",
        lookup.json
    );
    // A signed-out page stops reading.
    let out = mutate(&office, "POST", "/api/owner/logout", &owner, json!({})).await;
    assert_eq!(out.status, 200, "{}", out.json);
    assert_eq!(read(&office, LIST, &owner).await.status, 401);
    office.stop().await;
}

#[tokio::test]
async fn the_chat_app_reads_a_channels_history_beside_one_message() {
    let fixture = seed_with_history(true);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let around = read(
        &office,
        "/api/chatrooms/general/history/first?page=around",
        &owner,
    )
    .await;
    let mut expected = general();
    assert_eq!(
        data(&around),
        &json!({
            "roomId":"general","messageId":"first","messages":expected["messages"].take(),
            "olderMore":false,"newerMore":false,
        })
    );
    let newer = read(
        &office,
        "/api/chatrooms/general/history/first?page=newer",
        &owner,
    )
    .await;
    assert_eq!(ids(&data(&newer)["messages"]), ["deleted"]);
    let older = read(
        &office,
        "/api/chatrooms/general/history/first?page=older",
        &owner,
    )
    .await;
    assert_eq!(data(&older)["messages"], json!([]));

    for query in [
        "",
        "?page=sideways",
        "?page=around&since=1",
        "?page=older&page=newer",
    ] {
        let path = format!("/api/chatrooms/general/history/first{query}");
        let reply = read(&office, &path, &owner).await;
        refused(
            &reply,
            400,
            "INVALID_INPUT",
            "Expected page=around, older or newer",
        );
    }
    for (path, error) in [
        (
            "/api/chatrooms/missing/history/first",
            "No chatroom missing",
        ),
        (
            "/api/chatrooms/personal/history/first",
            "No chatroom personal",
        ),
        // A direct conversation has no history pages.
        ("/api/chatrooms/dm/history/visible", "Channel not found"),
        (
            "/api/chatrooms/general/history/visible",
            "Message is no longer available",
        ),
    ] {
        let reply = read(&office, &format!("{path}?page=around"), &owner).await;
        refused(&reply, 404, "NOT_FOUND", error);
    }
    let invited = read(
        &office,
        "/api/chatrooms/general/history/first?page=around",
        &guest,
    )
    .await;
    refused(
        &invited,
        403,
        "FORBIDDEN",
        "Verified owner browser required for channel search",
    );
    office.stop().await;
}
