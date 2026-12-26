use super::{GENERAL_POST, PASSWORD, Running, mutate, read, seed_with_history};
use serde_json::json;

const DETAIL: &str = "/api/office/rooms/general";

fn edit_path(id: &str) -> String {
    format!("{GENERAL_POST}/{id}")
}

#[tokio::test]
async fn the_owner_edits_their_own_message_and_the_edit_survives_restart() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let posted = mutate(
        &office,
        "POST",
        GENERAL_POST,
        &owner,
        json!({"text":"deploy X tonight"}),
    )
    .await;
    assert_eq!(posted.status, 200, "{}", posted.json);
    let id = posted.json["data"]["message"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = edit_path(&id);

    let edited = mutate(
        &office,
        "PUT",
        &path,
        &owner,
        json!({"text":"actually, do not deploy X"}),
    )
    .await;
    assert_eq!(edited.status, 200, "{}", edited.json);
    assert_eq!(edited.json["data"]["id"], id.as_str());
    assert_eq!(edited.json["data"]["text"], "actually, do not deploy X");
    assert!(edited.json["data"]["edited"].is_object());

    let same = mutate(
        &office,
        "PUT",
        &path,
        &owner,
        json!({"text":"actually, do not deploy X"}),
    )
    .await;
    assert_eq!(same.status, 200, "{}", same.json);
    assert_eq!(same.json["data"]["edited"], edited.json["data"]["edited"]);
    assert_edit_refusals(&office, &path, &owner, &guest).await;
    office.stop().await;

    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let page = read(&office, DETAIL, &owner).await;
    let shown = page.json["data"]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["id"] == id.as_str())
        .cloned()
        .unwrap();
    assert_eq!(shown["text"], "actually, do not deploy X");
    office.stop().await;
}

async fn assert_edit_refusals(office: &Running, path: &str, owner: &str, guest: &str) {
    let missing = edit_path("absent");
    for (target, cookie, body, status) in [
        (path, guest, json!({"text":"guest edit"}), 403),
        (missing.as_str(), owner, json!({"text":"anything"}), 404),
        (path, owner, json!({"text":""}), 400),
        (path, owner, json!({"text":"x", "extra":true}), 400),
    ] {
        let reply = mutate(office, "PUT", target, cookie, body).await;
        assert_eq!(reply.status, status, "{target}: {}", reply.json);
        assert_eq!(reply.json["success"], false);
    }
    let cross_site = office
        .call(
            "PUT",
            path,
            &json!({"text":"from elsewhere"}).to_string(),
            &[
                ("cookie", owner),
                ("origin", "http://elsewhere.example"),
                ("content-type", "application/json"),
            ],
        )
        .await;
    assert_eq!(cross_site.status, 403, "{}", cross_site.json);
}

#[tokio::test]
async fn the_owner_deletes_and_restores_a_message() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let posted = mutate(
        &office,
        "POST",
        GENERAL_POST,
        &owner,
        json!({"text":"remove me"}),
    )
    .await;
    let id = posted.json["data"]["message"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = edit_path(&id);
    let restore = format!("{path}/restore");

    let refused = mutate(&office, "DELETE", &path, &guest, json!({})).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    let deleted = mutate(&office, "DELETE", &path, &owner, json!({})).await;
    assert_eq!(deleted.status, 200, "{}", deleted.json);
    assert_eq!(deleted.json["data"], json!({"id": id, "deleted": true}));
    let twice = mutate(&office, "DELETE", &path, &owner, json!({})).await;
    assert_eq!(twice.status, 409, "{}", twice.json);
    assert_eq!(twice.json["errorCode"], "CONFLICT");

    let refused = mutate(&office, "POST", &restore, &guest, json!({})).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    let restored = mutate(&office, "POST", &restore, &owner, json!({})).await;
    assert_eq!(restored.status, 200, "{}", restored.json);
    assert_eq!(restored.json["data"], json!({"id": id, "deleted": false}));
    let page = read(&office, DETAIL, &owner).await;
    let shown = page.json["data"]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["id"] == id.as_str())
        .cloned()
        .unwrap();
    assert_eq!(shown["text"], "remove me");
    assert_eq!(shown["deleted"], false, "{shown}");
    office.stop().await;
}

#[tokio::test]
async fn the_owner_pins_and_unpins_a_channel_message() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let posted = mutate(
        &office,
        "POST",
        GENERAL_POST,
        &owner,
        json!({"text":"the plan"}),
    )
    .await;
    let id = posted.json["data"]["message"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let pin = format!("{}/pin", edit_path(&id));
    let refused = mutate(&office, "POST", &pin, &guest, json!({})).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    let pinned = mutate(&office, "POST", &pin, &owner, json!({})).await;
    assert_eq!(pinned.status, 200, "{}", pinned.json);
    assert_eq!(pinned.json["data"]["id"], id.as_str());
    assert_eq!(pinned.json["data"]["pinned"]["kind"], "user");
    let pins = read(&office, "/api/chatrooms/general/pins", &owner).await;
    assert_eq!(pins.status, 200, "{}", pins.json);
    assert!(
        pins.json["data"]["pins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["id"] == id.as_str()),
        "{}",
        pins.json
    );
    let unpinned = mutate(&office, "DELETE", &pin, &owner, json!({})).await;
    assert_eq!(unpinned.status, 200, "{}", unpinned.json);
    assert_eq!(
        unpinned.json["data"],
        json!({"id": id, "pinned": serde_json::Value::Null})
    );
    office.stop().await;
}

#[tokio::test]
async fn the_owner_closes_an_agents_poll_once() {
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
    let guest = office.login("invited", PASSWORD).await.cookie();
    let close = format!("{}/poll/close", edit_path("poll-1"));
    let refused = mutate(&office, "POST", &close, &guest, json!({})).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    let closed = mutate(&office, "POST", &close, &owner, json!({})).await;
    assert_eq!(closed.status, 200, "{}", closed.json);
    assert_eq!(closed.json["data"]["poll"]["question"], "Ship Friday?");
    assert!(
        closed.json["data"]["poll"]["closed"].is_object(),
        "{}",
        closed.json
    );
    let again = mutate(&office, "POST", &close, &owner, json!({})).await;
    assert_eq!(again.status, 409, "{}", again.json);
    office.stop().await;
}

#[tokio::test]
async fn the_owner_reacts_with_an_emoji_or_a_room_emote() {
    let fixture = seed_with_history(false);
    let emotes = fixture.0.join("chatroom-emotes");
    std::fs::create_dir_all(&emotes).unwrap();
    std::fs::write(
        emotes.join("index.json"),
        r#"[{"name":"party","scope":"general","file":"x.png","type":"image/png"}]"#,
    )
    .unwrap();
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let path = format!("{}/reactions", edit_path("first"));
    let refused = mutate(&office, "POST", &path, &guest, json!({"emoji":"👍"})).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    for (emoji, error) in [
        ("ok", "A reaction is one emoji or a :custom_emote:"),
        ("👍👍", "A reaction is one emoji or a :custom_emote:"),
        (":nope:", "No emote :nope: in this room"),
    ] {
        let bad = mutate(&office, "POST", &path, &owner, json!({"emoji": emoji})).await;
        assert_eq!(bad.status, 400, "{emoji}: {}", bad.json);
        assert_eq!(bad.json["error"], error, "{emoji}");
    }
    let liked = mutate(&office, "POST", &path, &owner, json!({"emoji":" 👍 "})).await;
    assert_eq!(liked.status, 200, "{}", liked.json);
    assert_eq!(liked.json["data"]["reactions"], json!({"👍": ["user"]}));
    let party = mutate(
        &office,
        "POST",
        &path,
        &owner,
        json!({"emoji":":party:","on":true}),
    )
    .await;
    assert_eq!(
        party.json["data"]["reactions"],
        json!({"👍": ["user"], ":party:": ["user"]})
    );
    mutate(
        &office,
        "POST",
        &path,
        &owner,
        json!({"emoji":":party:","on":false}),
    )
    .await;
    let cleared = mutate(&office, "POST", &path, &owner, json!({"emoji":"👍"})).await;
    assert_eq!(cleared.status, 200, "{}", cleared.json);
    assert_eq!(cleared.json["data"]["reactions"], json!({}));
    office.stop().await;
}

#[tokio::test]
async fn the_owner_votes_on_an_agents_poll() {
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
    let guest = office.login("invited", PASSWORD).await.cookie();
    let path = format!("{}/poll/vote", edit_path("poll-1"));
    let refused = mutate(&office, "POST", &path, &guest, json!({"options":["Yes"]})).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    let voted = mutate(&office, "POST", &path, &owner, json!({"options":[" Yes "]})).await;
    assert_eq!(voted.status, 200, "{}", voted.json);
    assert_eq!(voted.json["data"]["poll"]["votes"], json!({"user":["o1"]}));
    let unknown = mutate(&office, "POST", &path, &owner, json!({"options":["Maybe"]})).await;
    assert_eq!(unknown.status, 400, "{}", unknown.json);
    let withdrawn = mutate(&office, "POST", &path, &owner, json!({"options":[]})).await;
    assert_eq!(withdrawn.json["data"]["poll"]["votes"], json!({}));
    office.stop().await;
}

#[tokio::test]
async fn the_owner_asks_a_poll_and_votes_on_it() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let polls = "/api/chatrooms/general/polls";
    let lonely = mutate(
        &office,
        "POST",
        polls,
        &owner,
        json!({"question":"Ship?","options":["Yes"]}),
    )
    .await;
    assert_eq!(lonely.status, 400, "{}", lonely.json);
    let extra = mutate(
        &office,
        "POST",
        polls,
        &owner,
        json!({"question":"Ship?","options":["Yes","No"],"from":"someone"}),
    )
    .await;
    assert_eq!(extra.status, 400, "{}", extra.json);
    let asked = mutate(
        &office,
        "POST",
        polls,
        &owner,
        json!({"question":" Ship Friday? ","options":["Yes"," No "],"multi":true}),
    )
    .await;
    assert_eq!(asked.status, 200, "{}", asked.json);
    let message = &asked.json["data"]["message"];
    assert_eq!(message["text"], "Ship Friday?", "{message}");
    assert_eq!(message["from"]["kind"], "user", "{message}");
    assert_eq!(message["poll"]["question"], "Ship Friday?", "{message}");
    assert_eq!(message["poll"]["multi"], true, "{message}");
    assert_eq!(
        message["poll"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["label"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["Yes", "No"]
    );
    let id = message["id"].as_str().unwrap();
    let voted = mutate(
        &office,
        "POST",
        &format!("{}/poll/vote", edit_path(id)),
        &owner,
        json!({"options":["1","2"]}),
    )
    .await;
    assert_eq!(voted.status, 200, "{}", voted.json);
    assert_eq!(
        voted.json["data"]["poll"]["votes"]["user"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    office.stop().await;
}
