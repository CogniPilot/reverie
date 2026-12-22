use super::{PASSWORD, Reply, Running, mutate, seed, seed_with_history};
use serde_json::{Value, json};

const GENERAL: &str = "/api/chatrooms/general/read";

fn receipt(reply: &Reply) -> &Value {
    assert_eq!(reply.status, 200, "{}", reply.json);
    assert_eq!(reply.json["success"], true);
    &reply.json["data"]
}

#[tokio::test]
async fn the_owners_read_cursor_clears_never_moves_backward_and_survives_a_restart() {
    let data = seed_with_history(true);
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let read = |path: &'static str, body: Value| mutate(&office, "POST", path, &owner, body);

    // The agent's message at 8 is unread. The owner's own deleted message at 9 never counts.
    let half = read(GENERAL, json!({"at":5})).await;
    assert_eq!(
        receipt(&half),
        &json!({"userReadAt":5,"unread":1,"mentions":0})
    );
    let back = read(GENERAL, json!({"at":1})).await;
    assert_eq!(
        receipt(&back),
        &json!({"userReadAt":5,"unread":1,"mentions":0})
    );
    // A time in the future stops at the newest message.
    let future = read(GENERAL, json!({"at":9_999_999})).await;
    assert_eq!(
        receipt(&future),
        &json!({"userReadAt":9,"unread":0,"mentions":0})
    );
    // Every message of the owner's own conversation is a mention.
    let direct = read("/api/chatrooms/dm/read", json!({"at":8})).await;
    assert_eq!(
        receipt(&direct),
        &json!({"userReadAt":8,"unread":1,"mentions":1})
    );
    let all = read("/api/chatrooms/dm/read", json!({})).await;
    assert_eq!(
        receipt(&all),
        &json!({"userReadAt":9,"unread":0,"mentions":0})
    );
    // An empty room is read up to its creation, and one between agents counts nothing.
    let empty = read("/api/chatrooms/later/read", json!({})).await;
    assert_eq!(receipt(&empty)["userReadAt"], 200);
    let agents = read("/api/chatrooms/agents/read", json!({})).await;
    assert_eq!(
        receipt(&agents),
        &json!({"userReadAt":600,"unread":0,"mentions":0})
    );
    office.stop().await;

    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let kept = mutate(&office, "POST", GENERAL, &owner, json!({"at":1})).await;
    assert_eq!(receipt(&kept)["userReadAt"], 9);
    office.stop().await;
}

#[tokio::test]
async fn the_read_cursor_refuses_other_callers_malformed_bodies_and_unknown_rooms() {
    let data = seed();
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let refused = |reply: &Reply, status: u16, code: &str, error: &str| {
        assert_eq!(reply.status, status, "{}", reply.json);
        assert_eq!(
            reply.json,
            json!({"success":false,"error":error,"errorCode":code})
        );
    };

    let unsigned = office
        .call(
            "POST",
            GENERAL,
            "{}",
            &[("cookie", &owner), ("content-type", "application/json")],
        )
        .await;
    assert_eq!(unsigned.status, 403);
    let invited = mutate(&office, "POST", GENERAL, &guest, json!({})).await;
    refused(
        &invited,
        403,
        "FORBIDDEN",
        "Only the user marks a chatroom read",
    );
    for body in [
        json!({"at":"x"}),
        json!({"nope":1}),
        json!({"at":-1}),
        json!({"at":null}),
    ] {
        let reply = mutate(&office, "POST", GENERAL, &owner, body).await;
        refused(
            &reply,
            400,
            "INVALID_INPUT",
            "Give at as a time that is not negative, or leave it out",
        );
    }
    for id in ["missing", "personal"] {
        let path = format!("/api/chatrooms/{id}/read");
        let reply = mutate(&office, "POST", &path, &owner, json!({})).await;
        refused(&reply, 404, "NOT_FOUND", &format!("No chatroom {id}"));
    }
    // Nothing above moved the cursor.
    let first = mutate(&office, "POST", GENERAL, &owner, json!({"at":0})).await;
    assert_eq!(first.json["data"]["userReadAt"], 0);
    office.stop().await;
}
