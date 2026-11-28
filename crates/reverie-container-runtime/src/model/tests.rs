//! The front closes before a stop counts its requests.
use super::front::connect_when_ready;
use super::{Phase, Shared};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::time::timeout;

#[test]
fn close_publishes_stopping_and_refuses_while_a_request_is_open() {
    let shared = Shared::new();
    shared.phase.send_replace(Phase::Ready);
    shared.open.fetch_add(1, Ordering::SeqCst);
    assert!(!shared.close(Phase::Ready));
    assert_eq!(*shared.phase.borrow(), Phase::Ready);
    shared.open.fetch_sub(1, Ordering::SeqCst);
    assert!(shared.close(Phase::Ready));
    assert_eq!(*shared.phase.borrow(), Phase::Stopping);
}

#[tokio::test]
async fn a_request_that_arrives_while_the_server_stops_waits_for_the_next_start() {
    let directory =
        std::env::temp_dir().join(format!("reverie-model-front-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let upstream = directory.join("model.sock");
    let server = UnixListener::bind(&upstream).unwrap();
    let shared = Arc::new(Shared::new());
    shared.phase.send_replace(Phase::Ready);
    assert!(shared.close(Phase::Ready));
    // The server still listens, but the front is closed: the request waits instead of connecting.
    let waiting = tokio::spawn({
        let (shared, upstream) = (Arc::clone(&shared), upstream.clone());
        async move { connect_when_ready(&shared, &upstream).await.is_some() }
    });
    assert!(
        timeout(Duration::from_millis(600), server.accept())
            .await
            .is_err()
    );
    assert_eq!(shared.held(), 1);
    // The server is stopped and started again for this demand: the request connects then.
    shared.phase.send_replace(Phase::Stopped);
    shared.phase.send_replace(Phase::Loading);
    shared.phase.send_replace(Phase::Ready);
    let accepted = timeout(Duration::from_secs(5), server.accept()).await;
    assert!(accepted.is_ok_and(|result| result.is_ok()));
    assert!(waiting.await.unwrap());
    std::fs::remove_dir_all(&directory).unwrap();
}
