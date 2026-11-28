//! The office's model socket when the server runs in the model container.
//!
//! Every request is relayed byte for byte to the model container's front in the shared directory,
//! which holds it while the server loads and starts the server for it. While the model container
//! is not running (it is being started, the container engine refuses its GPU, or it exited), the
//! request waits here instead, for at most [`HOLD_LIMIT`], and is closed unanswered after that.
//! The laptops therefore see the model socket they always had, at the same path.
use super::front::HOLD_LIMIT;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::copy_bidirectional;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::{Instant, sleep};

/// How often a waiting request tries the model container again.
const RETRY: Duration = Duration::from_millis(250);

pub(super) async fn serve(listener: UnixListener, upstream: Arc<Path>) {
    loop {
        match listener.accept().await {
            Ok((client, _)) => {
                tokio::spawn(relay(client, Arc::clone(&upstream)));
            }
            // Out of descriptors, for example: the next accept may succeed.
            Err(_) => sleep(RETRY).await,
        }
    }
}

async fn relay(mut client: UnixStream, upstream: Arc<Path>) {
    let Some(mut server) = connect(&upstream).await else {
        return;
    };
    let _ = copy_bidirectional(&mut client, &mut server).await;
}

/// A connection to the model container's front, or nothing when it does not listen in time.
async fn connect(upstream: &Path) -> Option<UnixStream> {
    let deadline = Instant::now() + HOLD_LIMIT;
    loop {
        if let Ok(stream) = UnixStream::connect(upstream).await {
            return Some(stream);
        }
        if Instant::now() >= deadline {
            return None;
        }
        sleep(RETRY).await;
    }
}
