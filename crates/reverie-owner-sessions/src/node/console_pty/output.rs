//! Adapt Office callbacks to the application's ordered terminal event stream.
use super::observation::{DirectPtyExitCallback, publish_exit};
use napi::{Error, Result, Status, threadsafe_function::ThreadsafeFunction};
use reverie_application::office_sessions::console_terminal::{
    ExitPublication, TerminalEvents, TerminalExit,
};

pub(super) type DirectPtyOutput = ThreadsafeFunction<String, (), String, Status, false>;

pub(super) struct NodeTerminalEvents<'a> {
    pub(super) output: &'a DirectPtyOutput,
    pub(super) exit: &'a DirectPtyExitCallback,
}

impl TerminalEvents for NodeTerminalEvents<'_> {
    type Error = Error;

    async fn output(&self, text: String) -> Result<()> {
        self.output.call_async_catch(text).await
    }

    async fn exit(&self, event: TerminalExit, publication: ExitPublication) -> Result<()> {
        publish_exit(self.exit, event, publication).await
    }
}
