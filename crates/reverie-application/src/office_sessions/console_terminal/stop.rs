//! Stop the pinned child on the turn that checks live session authority.
use reverie_host::console_pty::ConsolePty;
use std::{future::Future, sync::Arc, time::Duration};
use tokio::time::timeout;

const EXIT_CALLBACK_GRACE: Duration = Duration::from_millis(100);

pub trait Admission {
    type Error;

    /// Check live authority and execute the effect inline on that same turn.
    /// An adapter must not defer the effect until after returning its decision.
    fn step<T: Send + 'static>(
        &self,
        effect: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = Result<T, Self::Error>> + Send;
}

#[derive(Debug)]
pub enum StopError<E> {
    Admission(E),
    CallbackPending,
    ExitUnconfirmed,
}

pub(super) async fn stop_console_child<A: Admission>(
    child: &Arc<ConsolePty>,
    admit: &A,
    exit_callback: Option<impl Future<Output = bool>>,
    drain: Duration,
) -> Result<bool, StopError<A::Error>> {
    let subject = Arc::clone(child);
    if let Some(stop) = admit
        .step(move || subject.begin_stop())
        .await
        .map_err(StopError::Admission)?
    {
        child.wait_for_exit().await;
        admit
            .step(move || stop.force())
            .await
            .map_err(StopError::Admission)?;
    } else if exit_callback.is_none() {
        return Ok(false);
    }
    if let Some(exit_callback) = exit_callback {
        confirm_exit(child, admit, exit_callback, drain).await?;
    }
    Ok(true)
}

async fn confirm_exit<A: Admission>(
    child: &Arc<ConsolePty>,
    admit: &A,
    exit_callback: impl Future<Output = bool>,
    drain: Duration,
) -> Result<(), StopError<A::Error>> {
    child.wait_for_exit().await;
    admit.step(|| ()).await.map_err(StopError::Admission)?;
    if !timeout(drain + EXIT_CALLBACK_GRACE, exit_callback)
        .await
        .map_err(|_| StopError::CallbackPending)?
    {
        return Err(StopError::ExitUnconfirmed);
    }
    let subject = Arc::clone(child);
    if !admit
        .step(move || subject.reaped())
        .await
        .map_err(StopError::Admission)?
    {
        return Err(StopError::ExitUnconfirmed);
    }
    Ok(())
}
