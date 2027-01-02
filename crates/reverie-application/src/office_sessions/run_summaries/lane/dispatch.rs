use super::*;
use reverie_contracts::terminal_lane_v1::run_summaries::{RegistryRequest, RunRequest};

impl SummaryRegistry {
    pub(super) fn dispatch(&mut self, request: Request) -> Result<Reply, Refusal> {
        match request {
            Request::Registry(request) => self.registry(request),
            Request::Run { handle, request } => self.run(handle, request),
        }
    }

    fn registry(&mut self, request: RegistryRequest) -> Result<Reply, Refusal> {
        match request {
            RegistryRequest::Create => {
                let handle = self.issue()?;
                self.owners.insert(handle, RunSummaries::new());
                Ok(Reply::Registry(handle))
            }
            RegistryRequest::Release { owner } => {
                self.owners.remove(&owner);
                Ok(Reply::Complete)
            }
            RegistryRequest::Size { owner } => Ok(Reply::Size(self.owner(owner)?.size())),
            RegistryRequest::Ids { owner } => Ok(Reply::Ids(self.owner(owner)?.ids())),
            RegistryRequest::Clear { owner } => {
                self.owner(owner)?.clear();
                Ok(Reply::Complete)
            }
            RegistryRequest::Finish { owner, id, now } => {
                Ok(completed(self.owner(owner)?.finish(&id, now.value())))
            }
            RegistryRequest::Open {
                owner,
                id,
                name,
                now,
                replace,
            } => {
                let handle = self.issue()?;
                let run = self.owner(owner)?.open(id, name, now.value(), replace);
                Ok(self.retain(handle, run))
            }
            RegistryRequest::Get { owner, id } => {
                let handle = self.issue()?;
                match self.owner(owner)?.get(&id) {
                    Some(run) => Ok(self.retain(handle, run)),
                    None => Ok(Reply::Run(None)),
                }
            }
        }
    }

    fn owner(&mut self, id: RequestId) -> Result<&mut RunSummaries, Refusal> {
        self.owners.get_mut(&id).ok_or(Refusal::REPLACED)
    }

    fn run(&mut self, handle: RequestId, request: RunRequest) -> Result<Reply, Refusal> {
        if matches!(request, RunRequest::Release) {
            self.runs.remove(&handle);
            return Ok(Reply::Complete);
        }
        let run = self.runs.get(&handle).ok_or(Refusal::REPLACED)?;
        Ok(run_reply(run, request))
    }
}

fn run_reply(run: &RunSummary, request: RunRequest) -> Reply {
    let result = match request {
        RunRequest::Summary { now } => return json(run.summary_json(now.value())),
        RunRequest::Recent { count } => return json(run.recent_json(count)),
        RunRequest::Name { name } => run.set_name(name),
        RunRequest::Activity { active, now } => run.record_activity(active, now.value()),
        RunRequest::Tokens { input, output, now } => {
            run.record_tokens(input.value(), output.value(), now.value())
        }
        RunRequest::Maintenance {
            compact,
            tokens,
            threshold,
            now,
        } => run.record_maintenance(compact, tokens.value(), threshold.value(), now.value()),
        RunRequest::Start {
            mode,
            directory,
            now,
        } => run.record_start(mode, directory, now.value()),
        RunRequest::Error {
            title,
            details,
            now,
        } => run.record_error(title, details, now.value()),
        RunRequest::Hook {
            event,
            details,
            metadata,
            now,
        } => run.record_hook(event, details, metadata, now.value()),
        RunRequest::Release => return Reply::Complete,
    };
    completed(result)
}

fn completed(result: Result<(), String>) -> Reply {
    match result {
        Ok(()) => Reply::Complete,
        Err(message) => Reply::Failure(message),
    }
}

fn json(result: Result<String, String>) -> Reply {
    match result {
        Ok(value) => Reply::Json(value),
        Err(message) => Reply::Failure(message),
    }
}
