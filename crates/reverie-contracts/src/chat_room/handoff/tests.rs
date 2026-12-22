use super::super::execute;
use serde_json::{Value, json};

fn plan(command: Value) -> Value {
    serde_json::from_str(&execute(&command.to_string()).unwrap()).unwrap()
}

fn handoff(rooms: Value) -> Value {
    json!({
        "op": "replaceSession", "member": "original", "successor": "replacement",
        "name": "Casey", "now": 135, "rooms": rooms,
        "retired": [
            {"sessionId": "previous", "successorId": "original", "futureField": [1, 2]},
            {"sessionId": "replacement", "successorId": "original"},
        ],
    })
}

#[test]
fn plans_the_whole_room_transfer_and_keeps_the_original_seat_for_restore() {
    let original = json!({
        "sessionId": "original", "role": "coordinator", "goal": "Review",
        "notify": "mentions", "futureMemberField": true,
    });
    let command = handoff(json!([
        {"id": "shared", "name": "Office", "owner": "owner",
         "members": [original, {"sessionId": "replacement", "role": "agent"}]},
        {"id": "private", "name": "Direct", "owner": "owner", "kind": "dm",
         "dm": ["user", "original"], "members": [{"sessionId": "original", "role": "agent"}]},
        {"id": "other", "name": "Other", "members": [{"sessionId": "someone-else"}]},
    ]));
    let prepared = plan(command);
    let result = &prepared["value"];
    let rooms = result["rooms"].as_array().unwrap();
    assert_eq!(rooms.len(), 2);
    assert_eq!(rooms[0]["id"], "shared");
    assert_eq!(rooms[0]["changes"]["keep"], json!([1]));
    assert_eq!(
        rooms[0]["changes"]["patches"],
        json!([[1, {
            "role": "coordinator", "goal": "Review", "notify": "mentions", "updatedAt": 135,
        }]])
    );
    assert_eq!(rooms[1]["changes"]["dm"], json!(["user", "replacement"]));
    assert_eq!(
        rooms[1]["changes"]["patches"][0][1]["sessionId"],
        "replacement"
    );
    let retired = result["retired"].as_array().unwrap();
    assert_eq!(retired.len(), 2);
    assert_eq!(retired[0]["futureField"], json!([1, 2]));
    assert_eq!(retired[1]["owner"], "owner");
    assert_eq!(retired[1]["successorId"], "replacement");
    assert_eq!(retired[1]["rooms"][0]["member"], original);
    assert_eq!(retired[1]["rooms"][1]["roomId"], "private");
}

#[test]
fn replay_without_an_original_seat_leaves_the_retirement_ledger_unchanged() {
    let command = handoff(json!([
        {"id": "shared", "name": "Office", "members": [{"sessionId": "replacement"}]},
    ]));
    assert_eq!(plan(command), json!({"value": null}));
}

#[test]
fn refuses_same_session_and_duplicate_room_inputs_before_any_effect() {
    let mut command = handoff(json!([]));
    command["successor"] = command["member"].clone();
    assert_eq!(
        plan(command),
        json!({"code": "INVALID_INPUT", "error": "That is the same session"})
    );
    let room = json!({"id": "duplicate", "name": "Office", "members": []});
    let duplicate = handoff(json!([room, room]));
    assert!(execute(&duplicate.to_string()).is_err());
}
