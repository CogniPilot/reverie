#[path = "people/cursor.rs"]
mod cursor;
#[path = "people/direct.rs"]
mod direct;
#[path = "people/edit.rs"]
mod edit;
#[path = "people/files.rs"]
mod files;
#[path = "people/manage.rs"]
mod manage;
#[path = "people/phone.rs"]
mod phone;
#[path = "people/playback.rs"]
mod playback;
#[path = "people/report.rs"]
mod report;
#[path = "people/retired.rs"]
mod retired;
#[path = "people/search.rs"]
mod search;
#[path = "people/view.rs"]
mod view;

use super::{Fixture, INVITED, PASSWORD, Raw, Reply, Running, account};
use reverie_store::chat_database::{Store, WindowInput, WindowMessage, WindowRoom};
use serde_json::{Value, json};

const ACCOUNTS: &str = "/api/office/accounts";
const ROOMS: &str = "/api/office/rooms";
const PRESENCE: &str = "/api/office/presence";
const GENERAL_POST: &str = "/api/chatrooms/general/messages";

fn seed_rooms(data: &Fixture, direct_history: bool) {
    let mut store = Store::open(&data.0.join("chat.db")).unwrap();
    let rows = [
        json!({"id":"later","name":"Later","createdAt":200}),
        json!({"id":"general","name":"General","createdAt":100,"topic":"Welcome","members":[{"sessionId":"private","lastName":"Agent Name","goal":"private goal"}]}),
        json!({"id":"archived","name":"Archived","createdAt":300,"archivedAt":42}),
        json!({"id":"dm","name":"","createdAt":500,"kind":"dm","dm":["user","employee"],"members":[{"sessionId":"employee","lastName":"Peer"},{"sessionId":"private","lastName":"Unrelated"}],"ownerHistoryAfter":{"owner":8,"other":-1}}),
        json!({"id":"agents","name":"","createdAt":600,"kind":"dm","dm":["employee","private"],"members":[{"sessionId":"employee"},{"sessionId":"private"}]}),
        json!({"id":"departed","name":"","createdAt":700,"kind":"dm","dm":["employee","user"],"members":[]}),
        json!({"id":"personal","name":"Personal","createdAt":400,"owner":"other"}),
    ];
    let live = rows
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let wires = rows.iter().map(Value::to_string).collect::<Vec<_>>();
    let messages = [
        (
            "general",
            "first",
            r#"{"id":"first","roomId":"general","at":8,"text":"Visible message","from":{"kind":"agent","name":"Agent Name","sessionId":"private","employeeId":"secret"},"phoneWakes":["private"],"attachments":[{"path":"secret"}],"replyTo":"private","pinned":{"kind":"user","by":"Owner","at":17}}"#,
        ),
        (
            "general",
            "deleted",
            r#"{"id":"deleted","roomId":"general","at":9,"text":"Private deleted text","from":{"kind":"user","name":"Owner","humanId":"owner","mark":"owner_typed"},"deleted":{"at":10,"attachments":[{"path":"secret"}]}}"#,
        ),
        (
            "dm",
            "cleared",
            r#"{"id":"cleared","roomId":"dm","at":8,"text":"Previously cleared","from":{"kind":"agent","name":"Peer","sessionId":"employee"},"pinned":{"kind":"user","by":"Owner","at":17}}"#,
        ),
        (
            "dm",
            "visible",
            r#"{"id":"visible","roomId":"dm","at":9,"text":"Visible direct message","from":{"kind":"agent","name":"Peer","sessionId":"employee"},"pinned":{"kind":"user","by":"Owner","at":18}}"#,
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
                .filter(|(room, _, _)| id == room && (*room != "dm" || direct_history))
                .map(|(_, id, data)| WindowMessage { id, data })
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
async fn native_pins_are_scoped_to_the_browser_and_visible_through_the_cli() {
    let data = seed_with_history(true);
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let shared = read(&running, &format!("{ROOMS}/general/pins"), &guest).await;
    assert_eq!(shared.status, 200);
    assert_eq!(
        shared.json["data"]["pins"],
        json!([{"id":"first","roomId":"general","at":8,"text":"Visible message","pinned":{"kind":"user","by":"Owner","at":17},"from":{"kind":"agent","name":"Agent Name"}}])
    );
    let dialog = read(&running, "/api/chatrooms/general/pins", &guest).await;
    assert_eq!(dialog.status, 200);
    assert_eq!(dialog.json, shared.json);
    for room in ["dm", "later", "personal", "archived"] {
        assert_eq!(
            read(&running, &format!("{ROOMS}/{room}/pins"), &guest)
                .await
                .status,
            404
        );
    }
    let direct = read(&running, &format!("{ROOMS}/dm/pins"), &owner).await;
    assert_eq!(direct.status, 200);
    assert_eq!(direct.json["data"]["pins"][0]["id"], "visible");
    assert_eq!(direct.json["data"]["pins"].as_array().unwrap().len(), 1);
    if std::env::var_os("REVERIE_TEST_BACKEND").is_some() {
        let cli = native_cli_chat(&running, &owner, &["pins", "--room", "General"]).await;
        assert_eq!(cli["data"]["pins"], shared.json["data"]["pins"]);
    }
    running.stop().await;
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

#[tokio::test]
async fn native_channel_posts_survive_restart_with_their_verified_authors_and_reply() {
    let data = seed();
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let posted = mutate(
        &running,
        "POST",
        GENERAL_POST,
        &owner,
        json!({
            "text": "  Ship it 🌱  ", "replyTo": "first", "to": ["private"]
        }),
    )
    .await;
    assert_eq!(posted.status, 200, "{}", posted.json);
    let first = &posted.json["data"]["message"];
    assert_eq!(first["text"], "Ship it 🌱");
    assert_eq!(first["replyTo"], "first");
    assert_eq!(first["to"], json!(["private"]));
    assert_eq!(
        first["from"],
        json!({"kind":"user","name":"owner","humanId":"owner","mark":"owner_typed"})
    );
    let reply = mutate(
        &running,
        "POST",
        GENERAL_POST,
        &guest,
        json!({"text":"I agree"}),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    let second = &reply.json["data"]["message"];
    assert_eq!(
        second["from"],
        json!({"kind":"human","name":"Invited Human","humanId":INVITED,"access":"limited"})
    );
    assert!(first["at"].as_f64().unwrap() < second["at"].as_f64().unwrap());
    running.stop().await;

    let file = std::fs::read_dir(data.0.join("chat-archive"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let archive = std::fs::read_to_string(file.path()).unwrap();
    assert!(archive.contains(first["id"].as_str().unwrap()));
    assert!(archive.contains(second["id"].as_str().unwrap()));
    let restarted = Running::start(&data.0).await;
    let owner = restarted.login("owner", PASSWORD).await.cookie();
    let room = read(&restarted, &format!("{ROOMS}/general"), &owner).await;
    let messages = room.json["data"]["messages"].as_array().unwrap();
    assert_eq!(messages[2]["id"], first["id"]);
    assert_eq!(messages[3]["id"], second["id"]);
    restarted.stop().await;
}

#[tokio::test]
async fn native_channel_posts_refuse_cross_origin_hidden_rooms_and_invalid_replies() {
    let data = seed();
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    assert_eq!(
        running
            .call(
                "POST",
                GENERAL_POST,
                r#"{"text":"unsigned origin"}"#,
                &[("cookie", &owner), ("content-type", "application/json")]
            )
            .await
            .status,
        403
    );
    for id in ["dm", "personal", "archived", "missing", "later"] {
        let path = format!("/api/chatrooms/{id}/messages");
        assert_eq!(
            mutate(
                &running,
                "POST",
                &path,
                &guest,
                json!({"text":"outside scope"})
            )
            .await
            .status,
            404
        );
    }
    for body in [
        json!({"text":"spoof","from":{"kind":"user","name":"owner"}}),
        json!({"text":"deleted target","replyTo":"deleted"}),
        json!({"text":"missing target","replyTo":"outside"}),
        json!({"text":"invalid recipient","to":["outside"]}),
        json!({"text":"  "}),
    ] {
        let reply = mutate(&running, "POST", GENERAL_POST, &owner, body).await;
        assert_eq!(reply.status, 400, "{}", reply.json);
    }
    assert!(!data.0.join("chat-archive").exists());
    let store = Store::open(&data.0.join("chat.db")).unwrap();
    assert_eq!(store.counts().unwrap().messages, 2);
    running.stop().await;
}

fn seed() -> Fixture {
    seed_with_history(false)
}

fn seed_with_history(direct_history: bool) -> Fixture {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.write("office-people.json", json!({
        "version":1, "people":[{"id":INVITED,"role":"limited","name":"Invited Human","rooms":["general","dm","personal","archived"],"readAt":{"general":100}}]
    }));
    seed_rooms(&data, direct_history);
    data
}

#[tokio::test]
#[ignore = "requires REVERIE_TEST_BACKEND pointing to the built native CLI"]
async fn native_cli_posts_by_channel_name_and_returns_the_confirmed_message_id() {
    let data = seed_with_history(true);
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    for (selector, room_id, reply_to, posted_index) in [
        ("General", "general", "first", 2),
        ("Peer", "dm", "visible", 1),
    ] {
        let posted = native_cli_chat(
            &running,
            &owner,
            &["say", selector, "From the Rust CLI", "--reply-to", reply_to],
        )
        .await;
        assert_eq!(posted["data"]["message"]["replyTo"], reply_to);
        let room = read(&running, &format!("{ROOMS}/{room_id}"), &owner).await;
        assert_eq!(
            room.json["data"]["messages"][posted_index]["id"],
            posted["data"]["message"]["id"]
        );
    }
    let cleared = native_cli_chat(&running, &owner, &["clear-history", "Peer"]).await;
    let page = read(&running, &format!("{ROOMS}/dm"), &owner).await;
    assert_eq!(cleared["data"]["id"], "dm");
    assert_eq!(
        page.json["data"]["historyAfter"],
        cleared["data"]["historyAfter"]
    );
    assert_eq!(page.json["data"]["messages"], json!([]));
    running.stop().await;
}

pub(super) async fn native_cli_chat(running: &Running, owner: &str, arguments: &[&str]) -> Value {
    use std::{env, process::Stdio};
    use tokio::{io::AsyncWriteExt, process::Command};

    let backend = env::var_os("REVERIE_TEST_BACKEND").expect("use the built native CLI");
    let mut child = Command::new(backend)
        .env_clear()
        .env("REVERIE_API_URL", format!("http://{}", running.authority))
        .args(["--office", "chat"])
        .args(arguments)
        .args(["--session-stdin", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(owner.as_bytes())
        .await
        .unwrap();
    let result = child.wait_with_output().await.unwrap();
    assert!(result.status.success(), "{result:?}");
    serde_json::from_slice(&result.stdout).unwrap()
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
