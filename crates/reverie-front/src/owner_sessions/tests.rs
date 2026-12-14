use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

async fn exchange(socket: &mut UnixStream, wire: &[u8]) -> Value {
    socket
        .write_u32(wire.len().try_into().unwrap())
        .await
        .unwrap();
    socket.write_all(wire).await.unwrap();
    let size = socket.read_u32().await.unwrap();
    assert!(size > 0 && usize::try_from(size).unwrap() <= MAX_OFFICE_FRAME);
    let mut reply = vec![0; size as usize];
    socket.read_exact(&mut reply).await.unwrap();
    serde_json::from_slice(&reply).unwrap()
}

fn channel() -> (UnixStream, SessionLane) {
    let (client, server) = UnixStream::pair().unwrap();
    let lane = SessionLane::start(
        server,
        None,
        OwnerStreams::default(),
        SessionRegistry::default(),
        #[cfg(target_os = "linux")]
        crate::owner_identity::Gate::from_environment(),
    );
    (client, lane)
}

#[tokio::test]
async fn a_refused_request_leaves_the_owner_session_channel_usable() {
    let (mut client, _lane) = channel();
    let issue = json!({
        "version":1, "scope":"owner", "request": {
            "op":"issue", "nowMs":10, "observedEpoch":1,
            "account": {"version":1,"username":"fixture","epoch":1,"passwordChangedAt":1,
                "mustChange":false,"password":{"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"00","hash":"11"}}
        }
    });
    let issued = exchange(&mut client, &serde_json::to_vec(&issue).unwrap()).await;
    let token = issued["token"].as_str().unwrap();
    let key = format!("{:x}", Sha256::digest(token.as_bytes()));
    let lookup = json!({
        "version":1, "scope":"owner", "request": {
            "op":"lookup", "key":key, "nowMs":11, "observed":{"epoch":1,"mustChange":false},"touch":false
        }
    });
    let refused = exchange(
        &mut client,
        br#"{"version":1,"scope":"owner","request":{}}"#,
    )
    .await;
    assert_eq!(refused, json!({"outcome":"unavailable"}));
    let current = exchange(&mut client, &serde_json::to_vec(&lookup).unwrap()).await;
    assert_eq!(current, json!({"outcome":"current","restricted":false}));
}

#[tokio::test]
async fn an_invalid_frame_length_closes_the_channel() {
    let (mut client, _lane) = channel();
    client.write_u32(0).await.unwrap();
    let read = tokio::time::timeout(FRAME_TIMEOUT, client.read(&mut [0]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read, 0);
}
