//! Execute effects on the Office turn that checks the original session.
use napi::{
    Error, Result, Status,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
    tokio::sync::oneshot,
};
use reverie_application::office_sessions::console_terminal::{Admission, StopError};

pub(super) type StopAdmission = ThreadsafeFunction<(), bool, (), Status, false>;
pub(super) struct ConsoleAdmission<'a>(pub(super) &'a StopAdmission);

impl Admission for ConsoleAdmission<'_> {
    type Error = Error;

    async fn step<T: Send + 'static>(
        &self,
        effect: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        let (reply, result) = oneshot::channel();
        // Keep admission and the effect on the same Office event-loop turn.
        let status = self.0.call_with_return_value(
            (),
            ThreadsafeFunctionCallMode::NonBlocking,
            move |current, _| {
                let value = current.and_then(|allowed| admitted_effect(allowed, effect));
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
}

fn admitted_effect<T>(allowed: bool, effect: impl FnOnce() -> T) -> Result<T> {
    if !allowed {
        return Err(Error::from_reason("Direct terminal stop authority changed"));
    }
    Ok(effect())
}

pub(super) fn stop_error(error: StopError<Error>) -> Error {
    match error {
        StopError::Admission(error) => error,
        StopError::CallbackPending => {
            Error::from_reason("Candidate cleanup required: original PTY callback is pending")
        }
        StopError::ExitUnconfirmed => {
            Error::from_reason("Candidate cleanup required: original PTY exit was not confirmed")
        }
    }
}
