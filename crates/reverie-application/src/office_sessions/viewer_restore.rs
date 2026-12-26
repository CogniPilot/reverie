//! Retry the initial laptop terminal restore for the lifetime of its Office runtime.
use std::{future::Future, time::Duration};
use tokio::{sync::watch, time::sleep};

const FIRST_RETRY_MS: u32 = 10_000;
const MAX_RETRY_MS: u32 = 300_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreStep {
    Settled,
    Retry,
    Retired,
}

/// Run at most one restore at a time. The attempt receives the delay it can report on failure.
/// Dropping the original runtime's lifetime sender discards the outstanding wait or retry.
pub async fn drive<F, E>(
    mut lifetime: watch::Receiver<()>,
    mut attempt: impl FnMut(u32) -> F,
) -> Result<(), E>
where
    F: Future<Output = Result<RestoreStep, E>>,
{
    let mut delay_ms = FIRST_RETRY_MS;
    loop {
        let step = tokio::select! {
            biased;
            _ = lifetime.changed() => return Ok(()),
            step = async { attempt(delay_ms).await } => step?,
        };
        if step != RestoreStep::Retry {
            return Ok(());
        }
        tokio::select! {
            biased;
            _ = lifetime.changed() => return Ok(()),
            () = sleep(Duration::from_millis(u64::from(delay_ms))) => {}
        }
        delay_ms = (delay_ms * 2).min(MAX_RETRY_MS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{convert::Infallible, future::ready};
    use tokio::{sync::oneshot, time::Instant};

    #[tokio::test(start_paused = true)]
    async fn retries_with_capped_backoff_until_restored() {
        let (_runtime, lifetime) = watch::channel(());
        let start = Instant::now();
        let mut attempts = Vec::new();
        drive(lifetime, |delay_ms| {
            attempts.push((start.elapsed().as_secs(), delay_ms));
            let step = match attempts.len() {
                8 => RestoreStep::Settled,
                _ => RestoreStep::Retry,
            };
            ready(Ok::<_, Infallible>(step))
        })
        .await
        .expect("restore driver");

        assert_eq!(
            attempts,
            [
                (0, 10_000),
                (10, 20_000),
                (30, 40_000),
                (70, 80_000),
                (150, 160_000),
                (310, 300_000),
                (610, 300_000),
                (910, 300_000),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn closing_the_original_runtime_cancels_the_retry() {
        let (runtime, lifetime) = watch::channel(());
        let (started, observed) = oneshot::channel();
        let mut started = Some(started);
        let worker = tokio::spawn(drive(lifetime, move |_| {
            started
                .take()
                .expect("a single restore attempt")
                .send(())
                .expect("restore observer");
            ready(Ok::<_, Infallible>(RestoreStep::Retry))
        }));
        observed.await.expect("first restore attempt");
        drop(runtime);
        worker.await.expect("driver task").expect("restore driver");
    }

    #[tokio::test]
    async fn closed_runtime_never_starts_a_restore() {
        let (runtime, lifetime) = watch::channel(());
        drop(runtime);
        drive(
            lifetime,
            |_| -> std::future::Ready<Result<RestoreStep, Infallible>> {
                panic!("a closed runtime cannot begin a restore");
            },
        )
        .await
        .expect("restore driver");
    }
}
