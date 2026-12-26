use super::{Fixture, INVITED, PASSWORD, PrivateTmux, Running, account, terminal_office};
use crate::{Reply, people::native_cli_chat};
use reverie_store::chat_database::{
    Store,
    office_rooms::{Audience, history},
    rebuild_from_archive,
};
use serde_json::{Value, json};

const OPEN: &str = "/api/chatrooms/dms";
const SESSION: &str = "fixture-tab";

#[tokio::test]
async fn opens_a_live_direct_conversation_and_reuses_it_after_restart() {
    let fixture = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&fixture.0) else {
        return;
    };
    fixture.write("owner-auth.json", account("owner", 1));
    fixture.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    fixture.roster(false);
    let office = terminal_office(&fixture).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    check_refusals(&fixture, &office, &owner, &guest, tmux.pid()).await;

    register(&fixture, tmux.pid(), None);
    let opened = match std::env::var_os("REVERIE_TEST_BACKEND") {
        Some(_) => native_cli_chat(&office, &owner, &["open-direct", SESSION]).await,
        None => {
            let opened = open(&office, &owner, SESSION).await;
            assert_eq!(opened.status, 200, "{}", opened.json);
            opened.json
        }
    };
    assert_eq!(opened["data"]["created"], true);
    assert_eq!(opened["data"]["dm"], json!(["user", SESSION]));
    let id = opened["data"]["id"].as_str().unwrap();
    let details = details(&office, &owner, id).await;
    assert_eq!(details.status, 200, "{}", details.json);
    assert_eq!(details.json["data"]["room"]["name"], "Current Agent");
    assert_eq!(details.json["data"]["messages"], json!([]));
    let post = send(
        &office,
        &owner,
        &format!("/api/chatrooms/{id}/messages"),
        json!({"text":"Testing the direct room"}),
    )
    .await;
    assert_eq!(post.status, 200, "{}", post.json);
    office.stop().await;

    let restarted = terminal_office(&fixture).await;
    let owner = restarted.login("owner", PASSWORD).await.cookie();
    let reused = open(&restarted, &owner, SESSION).await;
    assert_eq!(reused.status, 200, "{}", reused.json);
    assert_eq!(reused.json["data"]["created"], false);
    assert_eq!(reused.json["data"]["id"], id);
    restarted.stop().await;
    assert_eq!(
        Store::open(&fixture.0.join("chat.db"))
            .unwrap()
            .counts()
            .unwrap()
            .rooms,
        1
    );

    let rebuilt = fixture.0.join("rebuilt");
    std::fs::create_dir(&rebuilt).unwrap();
    rebuild_from_archive(&fixture.0.join("chat-archive"), &rebuilt.join("chat.db")).unwrap();
    let room = history(&rebuilt, id, Audience::PrimaryOwner)
        .unwrap()
        .unwrap();
    assert_eq!(room.room.name.get(), r#""Current Agent""#);
    assert_eq!(room.messages.len(), 1);
}

async fn check_refusals(fixture: &Fixture, office: &Running, owner: &str, guest: &str, pid: i32) {
    assert_eq!(open(office, guest, SESSION).await.status, 403);
    assert_eq!(open(office, owner, SESSION).await.status, 404);
    register(fixture, pid, Some("other-office"));
    assert_eq!(open(office, owner, SESSION).await.status, 404);
    register(fixture, pid + 1, None);
    assert_eq!(open(office, owner, SESSION).await.status, 404);
    let body = json!({"sessionId":SESSION}).to_string();
    assert_eq!(
        office
            .call(
                "POST",
                OPEN,
                &body,
                &[("cookie", owner), ("content-type", "application/json")]
            )
            .await
            .status,
        403
    );
    assert!(!fixture.0.join("chat.db").exists());
}

fn register(fixture: &Fixture, pid: i32, owner: Option<&str>) {
    fixture.write("mux-sessions.json", json!([{
        "sessionId": SESSION, "muxName":"reverie-ac", "pid":pid, "name":"Current Agent", "owner":owner,
    }]));
}

async fn details(office: &Running, owner: &str, id: &str) -> Reply {
    office
        .call(
            "GET",
            &format!("/api/office/rooms/{id}"),
            "",
            &[("cookie", owner)],
        )
        .await
}

async fn open(office: &Running, owner: &str, id: &str) -> Reply {
    send(office, owner, OPEN, json!({"sessionId":id})).await
}

async fn send(office: &Running, owner: &str, path: &str, value: Value) -> Reply {
    office
        .call(
            "POST",
            path,
            &value.to_string(),
            &[
                ("cookie", owner),
                ("origin", &format!("http://{}", office.authority)),
                ("content-type", "application/json"),
            ],
        )
        .await
}
