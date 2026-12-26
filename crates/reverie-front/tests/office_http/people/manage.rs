use super::{PASSWORD, ROOMS, Reply, Running, mutate, read, seed};
use serde_json::{Value, json};

const GENERAL: &str = "/api/chatrooms/general";

fn names(listing: &Reply) -> Vec<&str> {
    listing.json["data"]["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|room| room.get("kind").is_none())
        .map(|room| room["name"].as_str().unwrap())
        .collect()
}

fn refused(reply: &Reply, status: u16, code: &str, error: &str) {
    assert_eq!(reply.status, status, "{}", reply.json);
    assert_eq!(
        reply.json,
        json!({"success":false,"error":error,"errorCode":code})
    );
}

#[tokio::test]
async fn the_primary_owner_edits_places_and_archives_channels_across_a_restart() {
    let data = seed();
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let put = |path: &'static str, body: Value| mutate(&office, "PUT", path, &owner, body);

    let edited = put(GENERAL, json!({"name":"  Plans  ","topic":" Next week "})).await;
    assert_eq!(edited.status, 200, "{}", edited.json);
    assert_eq!(
        edited.json,
        json!({"success":true,"data":{
            "id":"general","name":"Plans","createdAt":100,"topic":"Next week",
            "visibility":"private","userReadAt":0,
        }})
    );
    let placed = put(
        "/api/chatrooms/general/placement",
        json!({"workspace":" Lab ","category":""}),
    )
    .await;
    assert_eq!(placed.status, 200, "{}", placed.json);
    assert_eq!(placed.json["data"]["workspace"], "Lab");
    assert!(placed.json["data"].get("category").is_none());
    let cleared = put(GENERAL, json!({"topic":""})).await;
    assert!(cleared.json["data"].get("topic").is_none());

    let archived = put("/api/chatrooms/later/archive", json!({"archived":true})).await;
    assert_eq!(archived.status, 200, "{}", archived.json);
    assert!(archived.json["data"]["archivedAt"].as_f64().unwrap() > 42.0);
    let restored = put("/api/chatrooms/archived/archive", json!({"archived":false})).await;
    assert_eq!(restored.status, 200, "{}", restored.json);
    assert!(restored.json["data"].get("archivedAt").is_none());
    assert_eq!(
        names(&read(&office, ROOMS, &owner).await),
        ["Plans", "Archived"]
    );
    office.stop().await;

    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let listing = read(&office, ROOMS, &owner).await;
    assert_eq!(names(&listing), ["Plans", "Archived"]);
    assert_eq!(listing.json["data"]["rooms"][0]["topic"], "");
    office.stop().await;
}

#[tokio::test]
async fn channel_settings_refuse_other_callers_invalid_requests_and_direct_rooms() {
    let data = seed();
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let unsigned = office
        .call(
            "PUT",
            GENERAL,
            r#"{"name":"Unsigned"}"#,
            &[("cookie", &owner), ("content-type", "application/json")],
        )
        .await;
    assert_eq!(unsigned.status, 403);
    for (path, body, error) in [
        (
            GENERAL,
            json!({"name":"Guest"}),
            "Only the user can rename a chatroom",
        ),
        (
            "/api/chatrooms/general/archive",
            json!({"archived":true}),
            "Only the user archives chatrooms",
        ),
        (
            "/api/chatrooms/general/placement",
            json!({"workspace":"Lab"}),
            "Only the user arranges chatrooms",
        ),
    ] {
        let reply = mutate(&office, "PUT", path, &guest, body).await;
        refused(&reply, 403, "FORBIDDEN", error);
    }
    let shape = "Give a name of 1 to 80 characters, a topic of at most 500, or both";
    for (path, body, error) in [
        (GENERAL, json!({}), "Give a name, a topic, or both"),
        (GENERAL, json!({"name":"   "}), shape),
        (GENERAL, json!({"name":"n".repeat(81)}), shape),
        (GENERAL, json!({"name":"Plans","owner":"other"}), shape),
        (GENERAL, json!({"name":null,"topic":"Plans"}), shape),
        (GENERAL, json!({"topic":"t".repeat(501)}), shape),
        (
            "/api/chatrooms/general/archive",
            json!({"archived":"yes"}),
            "Give archived as true or false",
        ),
        (
            "/api/chatrooms/general/placement",
            json!({"workspace":"w".repeat(41)}),
            "Give a workspace or a category of at most 40 characters",
        ),
    ] {
        let reply = mutate(&office, "PUT", path, &owner, body).await;
        refused(&reply, 400, "INVALID_INPUT", error);
    }
    for id in ["missing", "personal"] {
        let path = format!("/api/chatrooms/{id}/archive");
        let reply = mutate(&office, "PUT", &path, &owner, json!({"archived":true})).await;
        refused(&reply, 404, "NOT_FOUND", &format!("No chatroom {id}"));
    }
    let direct = mutate(
        &office,
        "PUT",
        "/api/chatrooms/dm/archive",
        &owner,
        json!({"archived":true}),
    )
    .await;
    refused(
        &direct,
        409,
        "CONFLICT",
        "A direct message cannot be archived",
    );
    let topic = mutate(
        &office,
        "PUT",
        "/api/chatrooms/dm",
        &owner,
        json!({"topic":"Plans"}),
    )
    .await;
    refused(
        &topic,
        400,
        "INVALID_INPUT",
        "A direct message has no topic",
    );
    assert_eq!(
        names(&read(&office, ROOMS, &owner).await),
        ["General", "Later"]
    );
    assert!(!data.0.join("chat-archive").exists());
    office.stop().await;
}

/// The room records journaled for `room`, oldest first.
fn journaled(data: &super::Fixture, room: &str) -> Vec<Value> {
    let mut records = Vec::new();
    for file in std::fs::read_dir(data.0.join("chat-archive")).unwrap() {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        for line in text.lines() {
            let line: Value = serde_json::from_str(line).unwrap();
            if line["kind"] == "room" && line["roomId"] == room {
                records.push(line["data"].clone());
            }
        }
    }
    records
}

#[tokio::test]
async fn the_primary_owner_creates_and_orders_channels_and_seated_creation_waits() {
    const CREATE: &str = "/api/chatrooms";
    const ORDER: &str = "/api/chatrooms/order";
    let data = seed();
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();

    let created = mutate(
        &office,
        "POST",
        CREATE,
        &owner,
        json!({"name":"  Plans  ","members":[]}),
    )
    .await;
    assert_eq!(created.status, 200, "{}", created.json);
    let room = &created.json["data"];
    let id = room["id"].as_str().unwrap().to_owned();
    assert_eq!(
        *room,
        json!({
            "id":id,"name":"Plans","createdAt":room["createdAt"],
            "visibility":"private","userReadAt":room["createdAt"],
        })
    );
    assert_eq!(
        journaled(&data, &id),
        [json!({
            "id":id,"name":"Plans","createdAt":room["createdAt"],
            "userReadAt":room["createdAt"],"members":[],
        })]
    );
    let seats = "This Office cannot seat members while it creates a channel yet. Create the channel without members";
    for body in [
        json!({"name":"Seated","members":[{"sessionId":"employee","goal":"Help"}]}),
        json!({"name":"Led","coordinatorSessionId":"employee"}),
    ] {
        let reply = mutate(&office, "POST", CREATE, &owner, body).await;
        refused(&reply, 501, "OPERATION_FAILED", seats);
    }
    for body in [
        json!({}),
        json!({"name":"   "}),
        json!({"name":"Plans","owner":"other"}),
        json!({"name":"Plans","members":[{"sessionId":" "}]}),
        json!({"name":"Plans","members":[{"sessionId":"employee","voice":"yes"}]}),
    ] {
        let reply = mutate(&office, "POST", CREATE, &owner, body).await;
        let shape = "Give a name of 1 to 80 characters, with at most 50 members";
        refused(&reply, 400, "INVALID_INPUT", shape);
    }
    let denied = mutate(&office, "POST", CREATE, &guest, json!({"name":"Guest"})).await;
    let wording = "Only the user or a coordinator can create chatrooms; ask the user";
    refused(&denied, 403, "FORBIDDEN", wording);

    let ids = json!({"ids":["later","dm","missing","general","later","personal"]});
    for _ in 0..2 {
        let ordered = mutate(&office, "PUT", ORDER, &owner, ids.clone()).await;
        assert_eq!(ordered.status, 200, "{}", ordered.json);
        assert_eq!(ordered.json, json!({"success":true,"data":{"placed":2}}));
    }
    assert_eq!(
        journaled(&data, "later"),
        [json!({
            "id":"later","name":"Later","createdAt":200,"position":1,
        })]
    );
    assert_eq!(journaled(&data, "general").len(), 1);
    assert_eq!(journaled(&data, "general")[0]["position"], 2);
    assert!(journaled(&data, "dm").is_empty());
    let denied = mutate(&office, "PUT", ORDER, &guest, ids).await;
    refused(
        &denied,
        403,
        "FORBIDDEN",
        "Only the user arranges chatrooms",
    );
    let invalid = mutate(&office, "PUT", ORDER, &owner, json!({"ids":[""]})).await;
    refused(
        &invalid,
        400,
        "INVALID_INPUT",
        "Give at most 200 channel ids",
    );
    office.stop().await;

    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    assert_eq!(
        names(&read(&office, ROOMS, &owner).await),
        ["General", "Later", "Plans"]
    );
    office.stop().await;
}

#[tokio::test]
async fn a_visibility_change_is_audited_and_announced_in_the_channel() {
    const VISIBILITY: &str = "/api/chatrooms/general/visibility";
    let data = seed();
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let put = |path: &'static str, body: Value| mutate(&office, "PUT", path, &owner, body);

    for _ in 0..2 {
        let public = put(VISIBILITY, json!({"visibility":"public"})).await;
        assert_eq!(public.status, 200, "{}", public.json);
        assert_eq!(public.json["data"]["visibility"], "public");
    }
    let audit = std::fs::read_to_string(data.0.join("chatrooms.json.audit.jsonl")).unwrap();
    let entries: Vec<Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0],
        json!({
            "at":entries[0]["at"],"action":"visibility","roomId":"general","by":"owner",
            "byKind":"user","from":"private","to":"public",
        })
    );
    let detail = read(&office, &format!("{ROOMS}/general"), &owner).await;
    let lines = detail.json["data"]["messages"].as_array().unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[2]["text"], "The owner made this channel public");
    assert_eq!(lines[2]["from"]["kind"], "system");
    assert_eq!(journaled(&data, "general").len(), 1);
    assert_eq!(journaled(&data, "general")[0]["visibility"], "public");
    let direct = put(
        "/api/chatrooms/dm/visibility",
        json!({"visibility":"public"}),
    )
    .await;
    refused(
        &direct,
        409,
        "CONFLICT",
        "A direct message is always private",
    );
    let invalid = put(VISIBILITY, json!({"visibility":"open"})).await;
    let shape = "Give visibility as public or private";
    refused(&invalid, 400, "INVALID_INPUT", shape);
    let denied = mutate(
        &office,
        "PUT",
        VISIBILITY,
        &guest,
        json!({"visibility":"private"}),
    )
    .await;
    let wording =
        "Only the user or someone with room settings rights makes a chatroom public or private";
    refused(&denied, 403, "FORBIDDEN", wording);

    office.stop().await;
}

#[tokio::test]
async fn a_member_keeps_its_notification_choice_and_only_agents_join_by_themselves() {
    const NOTIFY: &str = "/api/chatrooms/general/members/private/notify";
    let data = seed();
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let put = |path: &'static str, body: Value| mutate(&office, "PUT", path, &owner, body);

    let quiet = put(NOTIFY, json!({"mode":"mentions"})).await;
    assert_eq!(quiet.status, 200, "{}", quiet.json);
    assert_eq!(
        quiet.json,
        json!({"success":true,"data":{"member":{
            "sessionId":"private","lastName":"Agent Name","goal":"private goal",
            "notify":"mentions",
        }}})
    );
    let woken = put(NOTIFY, json!({"mode":"all"})).await;
    assert!(woken.json["data"]["member"].get("notify").is_none());
    let stranger = put(
        "/api/chatrooms/general/members/stranger/notify",
        json!({"mode":"mentions"}),
    )
    .await;
    refused(&stranger, 404, "NOT_FOUND", "No such member");
    let invalid = put(NOTIFY, json!({"mode":"never"})).await;
    refused(
        &invalid,
        400,
        "INVALID_INPUT",
        "Give mode as all or mentions",
    );
    let agents = "Verified owner or live agent session required";
    let denied = mutate(&office, "PUT", NOTIFY, &guest, json!({"mode":"all"})).await;
    refused(&denied, 403, "FORBIDDEN", agents);

    let origin = format!("http://{}", office.authority);
    for (cookie, wording) in [
        (
            &owner,
            "Only an agent joins a channel itself; the owner adds members",
        ),
        (&guest, agents),
    ] {
        let joined = office
            .call(
                "POST",
                "/api/chatrooms/general/join",
                "",
                &[("cookie", cookie), ("origin", &origin)],
            )
            .await;
        refused(&joined, 403, "FORBIDDEN", wording);
    }
    office.stop().await;
}

#[tokio::test]
async fn the_primary_owner_sets_how_a_channel_wakes_its_members() {
    let data = seed();
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let path = &format!("{GENERAL}/wake");
    let refused = mutate(&office, "PUT", path, &guest, json!({"mode":"all"})).await;
    assert_eq!(refused.status, 403, "{}", refused.json);
    assert_eq!(
        refused.json["error"],
        "Only the user sets how a chatroom wakes its members"
    );
    let bad = mutate(&office, "PUT", path, &owner, json!({"mode":"loud"})).await;
    assert_eq!(bad.status, 400, "{}", bad.json);
    let all = mutate(&office, "PUT", path, &owner, json!({"mode":"all"})).await;
    assert_eq!(all.status, 200, "{}", all.json);
    assert_eq!(all.json["data"]["wake"], "all", "{}", all.json);
    let cleared = mutate(&office, "PUT", path, &owner, json!({"mode":"default"})).await;
    assert_eq!(cleared.status, 200, "{}", cleared.json);
    assert!(
        cleared.json["data"].get("wake").is_none(),
        "{}",
        cleared.json
    );
    office.stop().await;
}
