use super::*;
use crate::subscription_usage::Status;
use std::{
    future::pending,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use tokio::time::sleep;

fn reading() -> Arc<Reading> {
    Arc::new(Reading {
        status: Status::SignedOut,
        auth_state: "signed-out",
        updated_at: 0,
        usage: None,
        usage_error: None,
    })
}

fn completed(batch: &Batch) -> Vec<usize> {
    batch.completed.iter().map(|(index, _)| *index).collect()
}

#[tokio::test(start_paused = true)]
async fn keeps_order_and_continues_after_a_failed_account() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let reads = (0..7).map(|index| {
        let active = active.clone();
        let peak = peak.clone();
        async move {
            peak.fetch_max(active.fetch_add(1, Relaxed) + 1, Relaxed);
            sleep(Duration::from_secs(7 - index as u64)).await;
            active.fetch_sub(1, Relaxed);
            (index, (index != 1).then(reading).ok_or(Unavailable))
        }
    });
    let batch = refresh(reads, Duration::from_secs(90)).await;
    assert_eq!(completed(&batch), [0, 2, 3, 4, 5, 6]);
    assert_eq!(peak.load(Relaxed), 3);
    assert_eq!(active.load(Relaxed), 0);
    assert_eq!(batch.failed, 1);
    assert!(!batch.timed_out);
}

#[tokio::test(start_paused = true)]
async fn returns_completed_observations_at_the_deadline_and_releases_a_stuck_read() {
    let (send, cancelled) = tokio::sync::oneshot::channel::<()>();
    let reads =
        [None, Some(send), None, None]
            .into_iter()
            .enumerate()
            .map(|(index, held)| async move {
                if let Some(held) = held {
                    pending::<()>().await;
                    drop(held);
                }
                sleep(Duration::from_secs(1)).await;
                (index, Ok(reading()))
            });
    let started = Instant::now();
    let batch = refresh(reads, Duration::from_secs(5)).await;
    assert_eq!(started.elapsed(), Duration::from_secs(5));
    assert_eq!(completed(&batch), [0, 2, 3]);
    assert!(batch.timed_out);
    assert!(cancelled.await.is_err());

    let next = refresh(
        std::iter::once(async { (0, Ok(reading())) }),
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(completed(&next), [0]);
    assert!(!next.timed_out);
}
