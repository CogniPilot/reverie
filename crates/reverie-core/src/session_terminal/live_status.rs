//! Public session status and the attached console process observation.

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Busy,
    Stopped,
    Error,
}

#[derive(Default)]
pub struct LiveStatus {
    status: Status,
    last_prompt_time: f64,
    client_pid: Option<f64>,
    task: Option<Vec<u16>>,
}

impl LiveStatus {
    pub fn status(&self) -> Status {
        self.status
    }

    pub fn set_status(&mut self, status: Status) {
        self.status = status;
    }

    pub fn conclude_idle(&mut self, at: f64) {
        self.status = Status::Idle;
        self.last_prompt_time = at;
    }

    pub fn last_prompt_time(&self) -> f64 {
        self.last_prompt_time
    }

    pub fn client_pid(&self) -> Option<f64> {
        self.client_pid
    }

    pub fn set_client_pid(&mut self, pid: Option<f64>) {
        self.client_pid = pid;
    }

    pub fn task(&self) -> Option<&[u16]> {
        self.task.as_deref()
    }

    pub fn assign_task(&mut self, task: Vec<u16>) {
        self.task = Some(task);
        self.status = Status::Busy;
    }

    pub fn finish_task(&mut self) -> Option<Vec<u16>> {
        self.status = Status::Idle;
        self.task.take()
    }

    pub fn client_exited(&mut self, failed: bool) {
        self.client_pid = None;
        self.status = if failed { Status::Error } else { Status::Idle };
    }

    pub fn console_stopped(&mut self, kill_pane: bool) {
        self.task = None;
        self.client_pid = None;
        self.status = if kill_pane {
            Status::Stopped
        } else {
            Status::Idle
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{LiveStatus, Status};

    #[test]
    fn observed_idle_sets_the_prompt_time_and_other_idle_transitions_preserve_it() {
        let mut session = LiveStatus::default();
        assert_eq!(session.last_prompt_time(), 0.0);

        session.set_status(Status::Busy);
        session.conclude_idle(1_234.0);
        assert_eq!(session.status(), Status::Idle);
        assert_eq!(session.last_prompt_time(), 1_234.0);

        session.assign_task(vec![1]);
        session.finish_task();
        session.client_exited(false);
        session.console_stopped(false);
        assert_eq!(session.status(), Status::Idle);
        assert_eq!(session.last_prompt_time(), 1_234.0);
    }
}
