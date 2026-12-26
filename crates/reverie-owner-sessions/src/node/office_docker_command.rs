use napi::bindgen_prelude::within_runtime_if_available;
use napi_derive::napi;
use reverie_host::office_docker_command::{
    CommandCompletion, CompletionFailure, PackagedDockerCommand,
};
use std::sync::Mutex;

#[napi]
pub struct OfficeDockerRun {
    issued: Mutex<Option<Result<PackagedDockerCommand, String>>>,
}

#[napi(object, object_from_js = false)]
#[derive(Default)]
pub struct OfficeDockerRunResult {
    pub status: &'static str,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub errno: Option<String>,
    pub lost_resource_process: bool,
}

#[napi]
impl OfficeDockerRun {
    #[napi(constructor)]
    pub fn new(arguments: Vec<String>, input: Option<String>, timeout_ms: Option<u32>) -> Self {
        let command = within_runtime_if_available(|| match timeout_ms {
            Some(timeout_ms) => PackagedDockerCommand::start(arguments, input, timeout_ms),
            None => PackagedDockerCommand::start_default(arguments, input),
        });
        Self {
            issued: Mutex::new(Some(command)),
        }
    }

    #[napi]
    pub async fn result(&self) -> OfficeDockerRunResult {
        let command = self.issued.lock().ok().and_then(|mut issued| issued.take());
        match command {
            Some(Ok(command)) => match command.finish().await {
                Ok(result) => completed(result),
                Err(failure) => failed(failure),
            },
            Some(Err(errno)) => OfficeDockerRunResult {
                status: "spawn-error",
                errno: Some(errno),
                ..Default::default()
            },
            None => failed(CompletionFailure::Io),
        }
    }
}

fn completed(result: CommandCompletion) -> OfficeDockerRunResult {
    OfficeDockerRunResult {
        status: "exited",
        exit_code: result.exit_code,
        signal: result.signal,
        stdout: Some(result.stdout),
        stderr: Some(result.stderr),
        errno: None,
        lost_resource_process: result.lost_resource_process,
    }
}

fn failed(failure: CompletionFailure) -> OfficeDockerRunResult {
    let status = match failure {
        CompletionFailure::Deadline => "deadline",
        CompletionFailure::StdoutOverflow => "stdout-overflow",
        CompletionFailure::StderrOverflow => "stderr-overflow",
        CompletionFailure::Io => "io",
    };
    OfficeDockerRunResult {
        status,
        ..Default::default()
    }
}
