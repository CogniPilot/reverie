//! The configured model socket. A request waits here until the server answers, then is relayed.
use super::{Phase, Shared};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::copy_bidirectional;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout_at};

/// The longest a request waits for the server to load before its connection is closed. A model
/// of about 17 GB loads in well under a minute from local storage; this leaves room for a slow
/// disk or a restart after a crash, and stays below the agents' own request timeouts.
pub(super) const HOLD_LIMIT: Duration = Duration::from_secs(3 * 60);
/// How often a waiting request tries again when the server is ready but did not take its
/// connection, which happens only in the moment between the server exiting and that being seen.
const RETRY: Duration = Duration::from_millis(250);

/// One more request on a counter, for as long as this lives.
struct Count {
    shared: Arc<Shared>,
    field: fn(&Shared) -> &AtomicUsize,
}

impl Count {
    fn new(shared: &Arc<Shared>, field: fn(&Shared) -> &AtomicUsize) -> Self {
        field(shared).fetch_add(1, Ordering::SeqCst);
        Self {
            shared: Arc::clone(shared),
            field,
        }
    }
}

impl Drop for Count {
    fn drop(&mut self) {
        (self.field)(&self.shared).fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) async fn serve(listener: UnixListener, shared: Arc<Shared>, upstream: Arc<Path>) {
    loop {
        match listener.accept().await {
            Ok((client, _)) => {
                tokio::spawn(relay(client, Arc::clone(&shared), Arc::clone(&upstream)));
            }
            // Out of descriptors, for example: the next accept may succeed.
            Err(_) => sleep(RETRY).await,
        }
    }
}

async fn relay(mut client: UnixStream, shared: Arc<Shared>, upstream: Arc<Path>) {
    // Counted open before the phase is read: a stop that misses this count has already closed the
    // front (`Shared::close`), so this request waits for the next start.
    let _open = Count::new(&shared, |shared| &shared.open);
    let Some(mut server) = connect_when_ready(&shared, &upstream).await else {
        return;
    };
    let _ = copy_bidirectional(&mut client, &mut server).await;
}

/// A connection to the server once it is ready, or nothing when it is not ready in time.
pub(super) async fn connect_when_ready(
    shared: &Arc<Shared>,
    upstream: &Path,
) -> Option<UnixStream> {
    let _held = Count::new(shared, |shared| &shared.held);
    shared.arrival.notify_one();
    let mut phase = shared.phase.subscribe();
    let deadline = Instant::now() + HOLD_LIMIT;
    loop {
        if *phase.borrow_and_update() == Phase::Ready
            && let Ok(stream) = UnixStream::connect(upstream).await
        {
            return Some(stream);
        }
        timeout_at(deadline, changed(&mut phase)).await.ok()?;
    }
}

async fn changed(phase: &mut watch::Receiver<Phase>) {
    tokio::select! {
        _ = phase.changed() => {}
        () = sleep(RETRY) => {}
    }
}
