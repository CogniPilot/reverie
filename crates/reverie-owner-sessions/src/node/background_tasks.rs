//! Publish native task transitions and snapshots through the console's event transport.
use napi::bindgen_prelude::{Either, Null, Utf16String};
use napi_derive::napi;
use reverie_core::background_tasks::{Finished, Task, Tasks};

#[napi]
#[derive(Default)]
pub struct OfficeBackgroundTasks(Tasks);

#[napi(object)]
pub struct OfficeTaskStart {
    pub id: Utf16String,
    pub description: Option<Utf16String>,
    pub prompt: Option<Utf16String>,
    pub agent: Option<Utf16String>,
    pub now: f64,
}

#[napi(object, object_from_js = false)]
pub struct OfficeBackgroundTask {
    pub id: Utf16String,
    pub parent_id: Either<Utf16String, Null>,
    pub description: Utf16String,
    pub subagent_type: Utf16String,
    pub status: String,
    pub start_time: f64,
    pub end_time: Option<f64>,
    pub output: Option<Utf16String>,
    pub children: Vec<Utf16String>,
}

impl OfficeBackgroundTask {
    fn snapshot(task: &Task, include_output: bool) -> Self {
        let result = task.result.as_ref();
        let status = match result {
            None => "running",
            Some(result) if result.failed => "failed",
            Some(_) => "completed",
        };
        Self {
            id: task.id.clone().into(),
            parent_id: task
                .parent
                .as_ref()
                .map_or(Either::B(Null), |id| Either::A(id.clone().into())),
            description: task.description.clone().into(),
            subagent_type: task.agent.clone().into(),
            status: status.into(),
            start_time: task.started,
            end_time: result.map(|row| row.at),
            output: result
                .filter(|_| include_output)
                .and_then(|row| row.output.clone().map(Into::into)),
            children: task.children.iter().cloned().map(Into::into).collect(),
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeTaskStats {
    pub total: u32,
    pub running: u32,
    pub completed: u32,
    pub failed: u32,
}

#[napi]
impl OfficeBackgroundTasks {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn start(&mut self, request: OfficeTaskStart) -> OfficeBackgroundTask {
        let task = self.0.start(
            request.id.to_vec(),
            request.description.map(|value| value.to_vec()),
            request.prompt.as_deref(),
            request.agent.map(|value| value.to_vec()),
            request.now,
        );
        OfficeBackgroundTask::snapshot(&task, true)
    }

    #[napi]
    pub fn finish(
        &mut self,
        id: Utf16String,
        now: f64,
        failed: bool,
        output: Option<Utf16String>,
    ) -> Option<OfficeBackgroundTask> {
        let result = Finished {
            at: now,
            failed,
            output: output.map(|value| value.to_vec()),
        };
        self.0
            .finish(&id, result)
            .map(|task| OfficeBackgroundTask::snapshot(&task, true))
    }

    #[napi]
    pub fn terminal(&mut self, text: String, now: f64) -> Vec<OfficeBackgroundTask> {
        self.0
            .terminal(&text, now, || {
                let id = crate::random_identifier().ok()?;
                Some(format!("terminal-{now}-{id}").encode_utf16().collect())
            })
            .iter()
            .map(|task| OfficeBackgroundTask::snapshot(task, true))
            .collect()
    }

    #[napi]
    pub fn get(&self, id: Utf16String) -> Option<OfficeBackgroundTask> {
        self.0
            .get(&id)
            .map(|task| OfficeBackgroundTask::snapshot(task, true))
    }

    #[napi]
    pub fn has(&self, id: Utf16String) -> bool {
        self.0.get(&id).is_some()
    }

    #[napi]
    pub fn rows(&self, roots_only: bool, include_output: bool) -> Vec<OfficeBackgroundTask> {
        self.0
            .rows()
            .filter(|task| !roots_only || task.parent.as_ref().is_none_or(Vec::is_empty))
            .map(|task| OfficeBackgroundTask::snapshot(task, include_output))
            .collect()
    }

    #[napi]
    pub fn stats(&self) -> OfficeTaskStats {
        let stats = self.0.stats();
        OfficeTaskStats {
            total: stats.running + stats.completed + stats.failed,
            running: stats.running,
            completed: stats.completed,
            failed: stats.failed,
        }
    }

    #[napi]
    pub fn clear(&mut self) {
        self.0.clear();
    }
}
