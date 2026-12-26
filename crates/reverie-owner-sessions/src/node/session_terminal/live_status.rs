use super::OfficeSessionTerminal;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_terminal::live_status::Status;

#[napi(string_enum = "lowercase")]
pub enum OfficeSessionStatus {
    Idle,
    Busy,
    Stopped,
    Error,
}

impl From<Status> for OfficeSessionStatus {
    fn from(status: Status) -> Self {
        match status {
            Status::Idle => Self::Idle,
            Status::Busy => Self::Busy,
            Status::Stopped => Self::Stopped,
            Status::Error => Self::Error,
        }
    }
}

impl From<OfficeSessionStatus> for Status {
    fn from(status: OfficeSessionStatus) -> Self {
        match status {
            OfficeSessionStatus::Idle => Self::Idle,
            OfficeSessionStatus::Busy => Self::Busy,
            OfficeSessionStatus::Stopped => Self::Stopped,
            OfficeSessionStatus::Error => Self::Error,
        }
    }
}

#[napi]
impl OfficeSessionTerminal {
    #[napi(getter)]
    pub fn status(&self) -> OfficeSessionStatus {
        self.terminal.live_status().status().into()
    }

    #[napi]
    pub fn update_status(&mut self, status: OfficeSessionStatus) {
        self.terminal.live_status_mut().set_status(status.into());
    }

    #[napi]
    pub fn conclude_idle(&mut self, at: f64) {
        self.terminal.live_status_mut().conclude_idle(at);
    }

    #[napi(getter)]
    pub fn last_prompt_time(&self) -> f64 {
        self.terminal.live_status().last_prompt_time()
    }

    #[napi(getter)]
    pub fn client_pid(&self) -> Option<f64> {
        self.terminal.live_status().client_pid()
    }

    #[napi]
    pub fn update_client_pid(&mut self, pid: Option<f64>) {
        self.terminal.live_status_mut().set_client_pid(pid);
    }

    #[napi(getter)]
    pub fn task(&self) -> Option<Utf16String> {
        self.terminal
            .live_status()
            .task()
            .map(|task| task.to_vec().into())
    }

    #[napi]
    pub fn assign_task(&mut self, task: Utf16String) {
        self.terminal.live_status_mut().assign_task(task.to_vec());
    }

    #[napi]
    pub fn finish_task(&mut self) -> Option<Utf16String> {
        self.terminal
            .live_status_mut()
            .finish_task()
            .map(Into::into)
    }
}
