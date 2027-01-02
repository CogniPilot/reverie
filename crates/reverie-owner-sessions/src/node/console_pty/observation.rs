//! Deliver an exit on the Office turn and settle its application receipt there.
use super::OfficeDirectPtyExit;
use napi::{
    Error, Result, Status,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use reverie_application::office_sessions::console_terminal::{
    ExitPublication, OutputError, TerminalExit,
};
use tokio::sync::oneshot;

pub(super) type DirectPtyExitCallback =
    ThreadsafeFunction<OfficeDirectPtyExit, (), OfficeDirectPtyExit, Status, false>;

pub(super) async fn publish_exit(
    exit: &DirectPtyExitCallback,
    event: TerminalExit,
    publication: ExitPublication,
) -> Result<()> {
    let (reply, result) = oneshot::channel();
    let status = exit.call_with_return_value(
        OfficeDirectPtyExit {
            exit_code: event.exit_code,
            output_error: event.output_error.map(|error| match error {
                OutputError::Io(error) => super::io_error(error).to_string(),
                OutputError::Delivery(error) => error,
            }),
        },
        ThreadsafeFunctionCallMode::NonBlocking,
        move |outcome, _| {
            publication.settle(outcome.is_ok());
            let _ = reply.send(outcome);
            Ok(())
        },
    );
    if status != Status::Ok {
        return Err(Error::new(
            status,
            "Direct terminal exit publication unavailable",
        ));
    }
    result
        .await
        .map_err(|_| Error::from_reason("Direct terminal exit publication did not settle"))?
}
