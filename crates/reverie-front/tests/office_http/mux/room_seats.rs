use super::{Fixture, PASSWORD, PrivateTmux, Running, account, terminal_office};
use reverie_store::chat_database::{Store, WindowInput, WindowRoom};
use serde_json::{Value, json};

const SESSION: &str = "fixture-tab";

fn seed_room(fixture: &Fixture) {
    let room = json!({
        "id":"plans","name":"Plans","createdAt":100,
        "members":[{"sessionId":SESSION,"lastName":"Kept"},{"sessionId":"departed"}],
    })
    .to_string();
    let live = ["plans".to_owned()];
    let selected = vec![WindowRoom {
        id: "plans",
        data: &room,
        week: None,
        messages: Vec::new(),
        visible: None,
    }];
    Store::open(&fixture.0.join("chat.db"))
        .unwrap()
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

fn register(fixture: &Fixture, pid: i32) {
    fixture.write(
        "mux-sessions.json",
        json!([{
            "sessionId":SESSION,"muxName":"reverie-ac","pid":pid,"name":"Current Agent","mode":"claude",
        }]),
    );
}

async fn members(office: &Running, owner: &str, path: &str) -> Value {
    let mut reply = office.call("GET", path, "", &[("cookie", owner)]).await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    match reply.json["data"].get_mut("rooms") {
        Some(rooms) => rooms[0]["members"].take(),
        None => reply.json["data"]["members"].take(),
    }
}

#[tokio::test]
async fn a_room_view_shows_whether_each_seats_registered_session_is_running() {
    let fixture = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&fixture.0) else {
        return;
    };
    fixture.write("owner-auth.json", account("owner", 1));
    seed_room(&fixture);
    register(&fixture, tmux.pid());
    let office = terminal_office(&fixture).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let running = json!([
        {"sessionId":SESSION,"lastName":"Kept","name":"Current Agent","mode":"claude",
         "alertMode":{"source":"default","mode":"ring"},"alive":true,"hue":members_hue(SESSION)},
        {"sessionId":"departed","name":"departed","alertMode":{"source":"default","mode":"ring"},
         "hue":members_hue("departed")},
    ]);
    for path in ["/api/chatrooms/plans", "/api/chatrooms"] {
        assert_eq!(members(&office, &owner, path).await, running, "{path}");
    }
    // The pane now runs another process than the registered one.
    register(&fixture, tmux.pid() + 1);
    let replaced = members(&office, &owner, "/api/chatrooms/plans").await;
    assert_eq!(replaced[0]["alive"], false);
    // Once the tmux server is gone its panes cannot be listed, so nothing is said.
    register(&fixture, tmux.pid());
    drop(tmux);
    let unlisted = members(&office, &owner, "/api/chatrooms/plans").await;
    assert!(unlisted[0].get("alive").is_none(), "{unlisted}");
    assert_eq!(unlisted[0]["mode"], "claude");
    office.stop().await;
}

fn members_hue(session: &str) -> u16 {
    reverie_core::chat_room::accent_hue(&session.encode_utf16().collect::<Vec<_>>())
}
