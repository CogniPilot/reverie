use super::{Fixture, INVITED, PASSWORD, Reply, Running, account};
use reverie_store::chat_database::{Store, WindowInput, WindowMessage, WindowRoom};
use serde_json::{Value, json};

const ACCOUNTS: &str = "/api/office/accounts";
const ROOMS: &str = "/api/office/rooms";
const PRESENCE: &str = "/api/office/presence";

fn seed_rooms(data: &Fixture) {
    let mut store = Store::open(&data.0.join("chat.db")).unwrap();
    let rows = [
        json!({"id":"later","name":"Later","createdAt":200}),
        json!({"id":"general","name":"General","createdAt":100,"topic":"Welcome","members":[{"sessionId":"private","lastName":"Agent Name","goal":"private goal"}]}),
        json!({"id":"archived","name":"Archived","createdAt":300,"archivedAt":42}),
        json!({"id":"dm","name":"","createdAt":500,"kind":"dm","dm":["user","employee"]}),
        json!({"id":"personal","name":"Personal","createdAt":400,"owner":"other"}),
    ];
    let live = rows
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let wires = rows.iter().map(Value::to_string).collect::<Vec<_>>();
    let messages = [
        (
            "first",
            r#"{"id":"first","roomId":"general","at":8,"text":"Visible message","from":{"kind":"agent","name":"Agent Name","sessionId":"private","employeeId":"secret"},"phoneWakes":["private"],"attachments":[{"path":"secret"}],"replyTo":"private"}"#,
        ),
        (
            "deleted",
            r#"{"id":"deleted","roomId":"general","at":9,"text":"Private deleted text","from":{"kind":"user","name":"Owner","humanId":"owner","mark":"owner_typed"},"deleted":{"at":10,"attachments":[{"path":"secret"}]}}"#,
        ),
    ];
    let selected = live
        .iter()
        .zip(&wires)
        .map(|(id, data)| WindowRoom {
            id,
            data,
            week: None,
            messages: messages
                .iter()
                .filter(|_| id == "general")
                .map(|(id, data)| WindowMessage { id, data })
                .collect(),
            visible: None,
        })
        .collect();
    store
        .sync_window(
            WindowInput {
                live: &live,
                limit: 1_000,
                selected,
            },
            None,
        )
        .unwrap();
}

#[tokio::test]
async fn native_detail_redacts_messages_and_presence_is_fenced_by_sessions_and_grants() {
    let data = seed();
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let presence = || format!("{PRESENCE}?roomId=general");

    let detail = read(&running, "/api/office/rooms/%67eneral", &guest).await;
    assert_eq!(detail.status, 200, "{}", detail.json);
    assert_eq!(
        detail.json["data"]["agents"],
        json!([{"name":"Agent Name"}])
    );
    assert_eq!(
        detail.json["data"]["messages"],
        json!([
        {"id":"first","at":8.0,"text":"Visible message","deleted":false,"from":{"kind":"agent","name":"Agent Name"}},
        {"id":"deleted","at":9.0,"text":"","deleted":true,"from":{"kind":"user","name":"Owner","humanId":"owner"}},
        ])
    );
    assert_eq!(
        detail.json["data"]["people"],
        json!([
            {"id":"owner","role":"owner","name":"owner","online":false},
            {"id":INVITED,"role":"limited","name":"Invited Human","online":false},
        ])
    );
    for id in ["dm", "personal", "archived", "later", "missing"] {
        assert_eq!(
            read(&running, &format!("{ROOMS}/{id}"), &guest)
                .await
                .status,
            404
        );
        assert_eq!(
            read(&running, &format!("{PRESENCE}?roomId={id}"), &guest)
                .await
                .status,
            404
        );
    }
    assert_eq!(
        read(&running, &format!("{PRESENCE}?roomId=dm"), &owner)
            .await
            .json["data"]["people"],
        json!([])
    );
    assert_eq!(
        running
            .call("POST", PRESENCE, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    assert_eq!(
        mutate(&running, "POST", PRESENCE, &guest, json!({}))
            .await
            .json["data"]["present"],
        true
    );
    assert_eq!(
        read(&running, &presence(), &owner).await.json["data"]["people"][1]["online"],
        true
    );
    assert_eq!(
        mutate(&running, "POST", "/api/owner/logout", &guest, json!({}))
            .await
            .status,
        200
    );
    assert_eq!(
        read(&running, &presence(), &owner).await.json["data"]["people"][1]["online"],
        false
    );
    assert_eq!(
        read(&running, &format!("{ROOMS}/general"), &guest)
            .await
            .status,
        401
    );
    running.stop().await;
}

async fn mutate(running: &Running, method: &str, path: &str, cookie: &str, body: Value) -> Reply {
    running
        .call(
            method,
            path,
            &body.to_string(),
            &[
                ("cookie", cookie),
                ("origin", &format!("http://{}", running.authority)),
                ("content-type", "application/json"),
            ],
        )
        .await
}

async fn read(running: &Running, path: &str, cookie: &str) -> Reply {
    running.call("GET", path, "", &[("cookie", cookie)]).await
}

fn seed() -> Fixture {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.write("office-people.json", json!({
        "version":1, "people":[{"id":INVITED,"role":"limited","name":"Invited Human","rooms":["general","dm","personal","archived"],"readAt":{"general":100}}]
    }));
    seed_rooms(&data);
    data
}

#[tokio::test]
async fn native_room_and_roster_reads_apply_live_scope_and_project_only_public_fields() {
    let data = seed();
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();

    let roster = read(&running, ACCOUNTS, &owner).await;
    assert_eq!(roster.status, 200, "{}", roster.json);
    assert_eq!(roster.headers["cache-control"], "no-store");
    assert_eq!(roster.json["data"]["self"]["primary"], true);
    assert_eq!(
        roster.json["data"]["people"][0],
        json!({
            "id":INVITED,"username":"invited","role":"limited","name":"Invited Human",
            "rooms":["general","dm","personal","archived"],"disabled":false
        })
    );
    assert_eq!(
        roster.json["data"]["rooms"],
        json!([
            {"id":"general","name":"General"},{"id":"later","name":"Later"}
        ])
    );
    assert_eq!(read(&running, ACCOUNTS, &guest).await.status, 403);
    assert_eq!(
        read(&running, ROOMS, &guest).await.json["data"]["rooms"],
        json!([
            {"id":"general","name":"General","topic":"Welcome"}
        ])
    );
    assert_eq!(
        read(&running, ROOMS, &owner).await.json["data"]["rooms"][1],
        json!({
            "id":"later","name":"Later","topic":""
        })
    );
    let blocked = running
        .call(
            "GET",
            ROOMS,
            "",
            &[("cookie", &owner), ("sec-fetch-site", "cross-site")],
        )
        .await;
    assert_eq!(blocked.status, 403);

    let updated = mutate(
        &running,
        "PUT",
        &format!("{ACCOUNTS}/{INVITED}"),
        &owner,
        json!({"rooms":["later"]}),
    )
    .await;
    assert_eq!(updated.status, 200, "{}", updated.json);
    assert_eq!(updated.json["data"]["person"]["rooms"], json!(["later"]));
    assert_eq!(read(&running, ROOMS, &guest).await.status, 401);
    let new_guest = running.login("invited", PASSWORD).await.cookie();
    assert_eq!(
        read(&running, ROOMS, &new_guest).await.json["data"]["rooms"][0]["id"],
        "later"
    );
    running.stop().await;
}

#[tokio::test]
async fn native_people_commands_validate_grants_and_keep_account_identity_on_reset() {
    let data = seed();
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let denied = running
        .call("PUT", "/api/office/me", "{}", &[("cookie", &guest)])
        .await;
    assert_eq!(denied.status, 403);

    let edited = mutate(
        &running,
        "PUT",
        "/api/office/me",
        &guest,
        json!({"name":"Renamed","avatar":null}),
    )
    .await;
    assert_eq!(edited.status, 200, "{}", edited.json);
    assert_eq!(edited.json["data"]["person"]["name"], "Renamed");
    assert!(edited.json["data"]["person"].get("avatar").is_none());
    assert_eq!(
        running.me(&guest).await.json["data"]["person"]["name"],
        "Renamed"
    );

    let invite = |rooms: Value| json!({"username":"new-guest","name":"New Guest","rooms":rooms});
    for rooms in [
        json!(["general", "general"]),
        json!(["archived"]),
        json!(["dm"]),
        json!(["personal"]),
        json!(["missing"]),
    ] {
        let refused = mutate(&running, "POST", ACCOUNTS, &owner, invite(rooms)).await;
        assert_eq!(refused.status, 400, "{}", refused.json);
    }
    let created = mutate(
        &running,
        "POST",
        ACCOUNTS,
        &owner,
        invite(json!(["general"])),
    )
    .await;
    assert_eq!(created.status, 200, "{}", created.json);
    let created = &created.json["data"];
    let id = created["person"]["id"].as_str().unwrap();
    let password = created["oneTimePassword"].as_str().unwrap();
    assert_eq!(created["person"]["role"], "limited");
    let restricted = running.login("new-guest", password).await.cookie();
    assert_eq!(read(&running, ROOMS, &restricted).await.status, 403);
    let reset = mutate(
        &running,
        "POST",
        &format!("{ACCOUNTS}/{id}/reset-password"),
        &owner,
        json!({}),
    )
    .await;
    assert_eq!(reset.status, 200, "{}", reset.json);
    assert_ne!(reset.json["data"]["oneTimePassword"], password);
    assert_eq!(read(&running, ROOMS, &restricted).await.status, 401);
    assert_eq!(
        read(&running, ACCOUNTS, &owner).await.json["data"]["people"][1]["id"],
        id
    );
    running.stop().await;
}
