//! Run the pinned child stop while consulting live Office authority for each effect.
use napi::{
    Error, Result, Status,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
    tokio::{sync::oneshot, time::timeout},
};
use reverie_host::console_pty::ConsolePty;
use std::{future::Future, sync::Arc, time::Duration};

const EXIT_CALLBACK_GRACE: Duration = Duration::from_millis(100);

pub(super) type StopAdmission = ThreadsafeFunction<(), bool, (), Status, false>;

pub(super) async fn stop_console_child<F: Future<Output = Result<()>>>(
    child: &Arc<ConsolePty>,
    admit: &StopAdmission,
    exit_callback: Option<F>,
    drain: Duration,
) -> Result<bool> {
    let subject = Arc::clone(child);
    if let Some(stop) = admitted_step(admit, move || subject.begin_stop()).await? {
        child.wait_for_exit().await;
        admitted_step(admit, move || stop.force()).await?;
    } else if exit_callback.is_none() {
        return Ok(false);
    }
    // A natural exit can win the race with TERM. It still needs the same
    // observer and reaping proof, without acquiring a new signal target.
    if let Some(exit_callback) = exit_callback {
        confirm_exit(child, admit, exit_callback, drain).await?;
    }
    Ok(true)
}

async fn confirm_exit(
    child: &Arc<ConsolePty>,
    admit: &StopAdmission,
    exit_callback: impl Future<Output = Result<()>>,
    drain: Duration,
) -> Result<()> {
    child.wait_for_exit().await;
    admitted_step(admit, || ()).await?;
    timeout(drain + EXIT_CALLBACK_GRACE, exit_callback)
        .await
        .map_err(|_| {
            Error::from_reason("Candidate cleanup required: original PTY callback is pending")
        })??;
    let subject = Arc::clone(child);
    if !admitted_step(admit, move || subject.reaped()).await? {
        return Err(Error::from_reason(
            "Candidate cleanup required: original PTY exit was not confirmed",
        ));
    }
    Ok(())
}

async fn admitted_step<T: Send + 'static>(
    admit: &StopAdmission,
    effect: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    let (reply, result) = oneshot::channel();
    // The return handler runs on the same Office event-loop turn as the
    // admission check. Yielding to the worker before signalling would let a
    // queued owner or transport change withdraw that check.
    let status = admit.call_with_return_value(
        (),
        ThreadsafeFunctionCallMode::NonBlocking,
        move |current, _| {
            let value = current.and_then(|allowed| {
                if allowed {
                    Ok(effect())
                } else {
                    Err(Error::from_reason("Direct terminal stop authority changed"))
                }
            });
            let _ = reply.send(value);
            Ok(())
        },
    );
    if status != Status::Ok {
        return Err(Error::new(
            status,
            "Direct terminal stop admission unavailable",
        ));
    }
    result
        .await
        .map_err(|_| Error::from_reason("Direct terminal stop admission did not settle"))?
}
