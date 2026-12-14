//! Actual Rust front + sealed TypeScript FrontChannel qualification.
#![cfg(target_os = "linux")]
#[path = "support/http_client.rs"]
mod http_client;
#[path = "support/secure_stream.rs"]
mod secure_stream;
#[path = "support/shutdown.rs"]
mod shutdown;
#[path = "support/sse.rs"]
mod sse;
#[path = "support/streams.rs"]
mod streams;
mod support;
use support::*;
#[test]
#[ignore = "requires pinned Node and compiled sealed REVERIE_FRONT_CHILD_FIXTURE"]
fn actual_adapter_hello_multigrant_echo_peer_and_real_sigterm_shutdown() {
    runtime().block_on(qualify_adapter());
}
async fn qualify_adapter() {
    let running = Running::start(Mode::Front).await;
    assert_eq!(
        body(&request(&running, "GET", "/hello", &[]).await.unwrap()),
        b"hello"
    );
    let sent = (0..300 * 1024).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    assert_eq!(
        body(&request(&running, "POST", "/echo", &sent).await.unwrap()),
        sent
    );
    let response = request(&running, "GET", "/peer", &[]).await.unwrap();
    let peer: serde_json::Value = serde_json::from_slice(body(&response)).unwrap();
    assert_eq!(peer["ip"], "127.0.0.1");
    assert_eq!(peer["localPort"], running.port);
    assert_eq!(peer["encrypted"], false);
    assert_eq!(peer["protocol"], "http");
    running.stop().await;
}

#[test]
#[ignore = "requires pinned Node and compiled sealed REVERIE_FRONT_CHILD_FIXTURE"]
fn actual_front_is_the_browser_session_owner() {
    runtime().block_on(qualify_owner_sessions());
}

async fn qualify_owner_sessions() {
    use serde_json::json;
    use sha2::{Digest, Sha256};

    let running = Running::start(Mode::Front).await;
    let issued = owner_call(&running, "owner", json!({
        "op": "issue", "nowMs": 10, "observedEpoch": 3,
        "account": { "version": 1, "username": "fixture", "epoch": 3, "passwordChangedAt": 1,
            "mustChange": false, "password": {"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"00","hash":"11"} }
    })).await;
    assert_eq!(issued["outcome"], "issued");
    let key = format!(
        "{:x}",
        Sha256::digest(issued["token"].as_str().unwrap().as_bytes())
    );
    let observation = json!({"op":"lookup","key":key,"nowMs":11,"observed":{"epoch":3,"mustChange":false},"touch":false});
    assert_eq!(
        owner_call(
            &running,
            "00000000-0000-4000-8000-000000000001",
            observation.clone()
        )
        .await["outcome"],
        "missing"
    );
    assert_eq!(
        owner_call(&running, "owner", observation.clone()).await["outcome"],
        "current"
    );
    let result = owner_call(&running, "owner", json!({"op":"revoke","key":key})).await;
    assert_eq!(result["outcome"], "cleared");
    assert_eq!(
        owner_call(&running, "owner", observation).await["outcome"],
        "missing"
    );
    let invited = "00000000-0000-4000-8000-000000000001";
    let next = owner_call(&running, invited, json!({
        "op": "issue", "nowMs": 10, "observedEpoch": 3,
        "account": { "version": 1, "username": "invited", "epoch": 3, "passwordChangedAt": 1,
            "mustChange": true, "password": {"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"00","hash":"11"} }
    })).await;
    let key = format!(
        "{:x}",
        Sha256::digest(next["token"].as_str().unwrap().as_bytes())
    );
    let check = json!({"op":"lookup","key":key,"nowMs":11,"observed":{"epoch":3,"mustChange":false},"touch":false});
    assert_eq!(
        owner_call(&running, invited, check.clone()).await["restricted"],
        true
    );
    running.stop().await;
    let restarted = Running::start(Mode::Front).await;
    assert_eq!(
        owner_call(&restarted, invited, check).await["outcome"],
        "missing"
    );
    restarted.stop().await;
}

async fn owner_call(
    running: &Running,
    scope: &str,
    request_value: serde_json::Value,
) -> serde_json::Value {
    let payload =
        serde_json::to_vec(&serde_json::json!({"scope":scope,"request":request_value})).unwrap();
    let response = request(running, "POST", "/fixture/owner-sessions", &payload)
        .await
        .unwrap();
    serde_json::from_slice(body(&response)).unwrap()
}
