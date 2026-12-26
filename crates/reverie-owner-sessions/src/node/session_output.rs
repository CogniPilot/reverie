use crate::node::{
    OfficePaneDeadline,
    background_tasks::{
        OfficeBackgroundTask, OfficeBackgroundTasks, OfficeTaskStats, OfficeTaskTransitions,
    },
};
use napi::{
    Error, Result,
    bindgen_prelude::{Env, PromiseRaw, Unknown, Utf16String},
};
use napi_derive::napi;
use reverie_core::session_output::{
    InteractiveBatch, InteractiveOutput, OutputDeadline, PromptOutput,
};
use tokio::sync::{oneshot, watch};

mod transcript;
pub(super) use transcript::{Fields, json_text, truthy};
use transcript::{Outcome, PromptTranscript, Usage};

#[napi(object, object_from_js = false)]
pub struct OfficeInteractiveBatch {
    pub text: Option<Utf16String>,
    pub deadline: Option<OfficePaneDeadline>,
}

#[napi(object, object_from_js = false)]
pub struct OfficePromptBatch {
    pub lines: Vec<Utf16String>,
    pub overflow: Option<Utf16String>,
    pub deadline: Option<OfficePaneDeadline>,
}

#[napi(object, object_from_js = false)]
pub struct OfficePromptLine {
    pub clean: Utf16String,
    pub message: bool,
    pub visible: bool,
    pub alias: Option<Utf16String>,
    pub text: Vec<Utf16String>,
    pub usage: Option<OfficePromptUsage>,
    pub result_cost: Option<f64>,
    pub raw_fallback: bool,
    pub task_ticket: Option<u32>,
}

#[napi(object, object_from_js = false)]
pub struct OfficePromptUsage {
    pub input: Option<f64>,
    pub output: Option<f64>,
}

impl From<Usage> for OfficePromptUsage {
    fn from(usage: Usage) -> Self {
        Self {
            input: usage.input,
            output: usage.output,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficePromptSettlement {
    pub kind: String,
    pub result_wire: Option<String>,
    pub cost: Option<f64>,
}

#[napi(object, object_from_js = false)]
pub struct OfficePromptResult {
    pub result: Utf16String,
    pub cost: f64,
}

#[napi(object, object_from_js = false)]
pub struct OfficePromptStart<'env> {
    pub run: u32,
    pub result: PromiseRaw<'env, OfficePromptResult>,
}

impl From<Outcome> for OfficePromptSettlement {
    fn from(outcome: Outcome) -> Self {
        let (kind, result_wire, cost) = match outcome {
            Outcome::Complete { result, cost } => ("complete", result, cost),
            Outcome::Failed => ("failed", None, None),
            Outcome::Plain => ("plain", None, None),
        };
        Self {
            kind: kind.into(),
            result_wire,
            cost,
        }
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeSessionOutput {
    interactive: InteractiveOutput,
    interactive_timer: Option<watch::Sender<()>>,
    prompt: PromptOutput,
    prompt_timer: Option<watch::Sender<()>>,
    prompt_run: PromptRun,
    transcript: PromptTranscript,
    background_tasks: OfficeBackgroundTasks,
    background_tasks_stopped: bool,
    last_task_ticket: u32,
    pending_task_line: Option<(u32, Vec<u16>)>,
}

#[derive(Default)]
struct PromptRun {
    last: u32,
    pending: Option<ActivePrompt>,
}

type PromptReply = oneshot::Sender<Result<OfficePromptResult>>;
type PromptResult = oneshot::Receiver<Result<OfficePromptResult>>;

struct ActivePrompt {
    run: u32,
    reply: PromptReply,
    settling: bool,
}

impl PromptRun {
    fn begin(&mut self) -> Option<(u32, PromptResult)> {
        if self.pending.is_some() {
            return None;
        }
        self.last = self.last.checked_add(1)?;
        let (reply, result) = oneshot::channel();
        self.pending = Some(ActivePrompt {
            run: self.last,
            reply,
            settling: false,
        });
        Some((self.last, result))
    }

    fn running(&self, run: u32) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.run == run && !pending.settling)
    }

    fn settle(&mut self, run: u32) -> bool {
        let Some(pending) = self.pending.as_mut() else {
            return false;
        };
        if pending.run != run || pending.settling {
            return false;
        }
        pending.settling = true;
        true
    }

    fn take(&mut self, run: u32, require_settlement: bool) -> Option<PromptReply> {
        let pending = self.pending.as_ref()?;
        if pending.run != run || (require_settlement && !pending.settling) {
            return None;
        }
        self.cancel()
    }

    fn cancel(&mut self) -> Option<PromptReply> {
        self.pending.take().map(|pending| pending.reply)
    }
}

#[napi]
impl OfficeSessionOutput {
    #[napi(constructor)]
    pub fn new(max_messages: Option<f64>) -> Self {
        Self {
            transcript: max_messages.map(PromptTranscript::new).unwrap_or_default(),
            ..Self::default()
        }
    }

    #[napi]
    pub fn push_interactive(
        &mut self,
        data: Utf16String,
        now: f64,
    ) -> Option<OfficeInteractiveBatch> {
        Some(match self.interactive.push(&data, now)? {
            InteractiveBatch::Parse(text) => {
                self.interactive_timer = None;
                OfficeInteractiveBatch {
                    text: Some(text.into()),
                    deadline: None,
                }
            }
            InteractiveBatch::Wait(ticket) => OfficeInteractiveBatch {
                text: None,
                deadline: Some(schedule(&mut self.interactive_timer, ticket)),
            },
        })
    }

    #[napi]
    pub fn flush_interactive(&mut self, id: u32, now: f64) -> Option<Utf16String> {
        let text = self.interactive.elapsed(id, now)?;
        self.interactive_timer = None;
        Some(text.into())
    }

    #[napi]
    pub fn discard_interactive(&mut self) {
        self.interactive_timer = None;
        self.interactive.discard();
    }

    /// Bind the one-shot completion to the original prompt run.
    #[napi]
    pub fn begin_prompt_run<'env>(
        &mut self,
        env: &'env Env,
    ) -> Result<Option<OfficePromptStart<'env>>> {
        let Some((run, completion)) = self.prompt_run.begin() else {
            return Ok(None);
        };
        match env.spawn_future(async move {
            completion
                .await
                .map_err(|_| Error::from_reason("The original prompt ended without a result"))?
        }) {
            Ok(result) => Ok(Some(OfficePromptStart { run, result })),
            Err(err) => {
                self.prompt_run.take(run, false);
                Err(err)
            }
        }
    }

    #[napi]
    pub fn settle_prompt_run(
        &mut self,
        run: u32,
        exit_code: i32,
    ) -> Option<OfficePromptSettlement> {
        if !self.prompt_run.settle(run) {
            return None;
        }
        self.pending_task_line = None;
        Some(self.transcript.outcome(exit_code).into())
    }

    #[napi]
    pub fn complete_prompt_run(&mut self, run: u32, result: Utf16String, cost: f64) -> bool {
        let Some(reply) = self.prompt_run.take(run, true) else {
            return false;
        };
        let _ = reply.send(Ok(OfficePromptResult { result, cost }));
        true
    }

    #[napi]
    pub fn reject_prompt_run(&mut self, run: u32, error: Unknown<'_>) -> bool {
        let Some(reply) = self.prompt_run.take(run, false) else {
            return false;
        };
        self.pending_task_line = None;
        let _ = reply.send(Err(Error::from_unknown_without_coercion(error)));
        true
    }

    #[napi]
    pub fn cancel_prompt_run(&mut self) {
        if let Some(reply) = self.prompt_run.cancel() {
            self.pending_task_line = None;
            let _ = reply.send(Err(Error::from_reason("Session stopped")));
        }
    }

    #[napi]
    pub fn observe_prompt_line(&mut self, run: u32, raw: Utf16String) -> Option<OfficePromptLine> {
        if !self.prompt_run.running(run) {
            return None;
        }
        let line = self.transcript.record(&raw);
        let task_ticket = self.stage_prompt_tasks(line.message, &line.clean);
        Some(OfficePromptLine {
            clean: line.clean.into(),
            message: line.message,
            visible: line.visible,
            alias: line.effects.alias.map(Into::into),
            text: line.effects.text.into_iter().map(Into::into).collect(),
            usage: line.effects.usage.map(Into::into),
            result_cost: line.effects.result_cost,
            raw_fallback: line.effects.raw_fallback,
            task_ticket,
        })
    }

    #[napi]
    pub fn observe_prompt_tasks(
        &mut self,
        run: u32,
        ticket: u32,
        now: f64,
    ) -> Option<OfficeTaskTransitions> {
        if !self.prompt_run.running(run) || self.pending_task_line.as_ref()?.0 != ticket {
            return None;
        }
        let (_, wire) = self.pending_task_line.take()?;
        Some(self.background_tasks.observe_message(wire.into(), now))
    }

    #[napi]
    pub fn background_task_rows(&self, include_output: bool) -> Vec<OfficeBackgroundTask> {
        self.background_tasks.rows(true, include_output)
    }

    #[napi]
    pub fn background_task_stats(&self) -> OfficeTaskStats {
        self.background_tasks.stats()
    }

    #[napi]
    pub fn clear_background_tasks(&mut self) {
        self.pending_task_line = None;
        self.background_tasks.clear();
    }

    #[napi]
    pub fn stop_background_tasks(&mut self) {
        self.background_tasks_stopped = true;
        self.clear_background_tasks();
    }

    #[napi(getter)]
    pub fn prompt_message_count(&self) -> u32 {
        u32::try_from(self.transcript.len()).unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn prompt_messages(&self) -> Vec<Utf16String> {
        self.transcript
            .messages()
            .map(|wire| wire.to_vec().into())
            .collect()
    }

    #[napi]
    pub fn clear_prompt_messages(&mut self) {
        self.pending_task_line = None;
        self.transcript.clear();
    }

    #[napi]
    pub fn push_prompt(&mut self, data: Utf16String) -> OfficePromptBatch {
        let batch = self.prompt.push(&data);
        if !self.prompt.pending() {
            self.prompt_timer = None;
        }
        OfficePromptBatch {
            lines: batch.lines.into_iter().map(Into::into).collect(),
            overflow: batch.overflow.map(Into::into),
            deadline: batch
                .deadline
                .map(|ticket| schedule(&mut self.prompt_timer, ticket)),
        }
    }

    #[napi]
    pub fn flush_prompt(&mut self, id: u32) -> Option<Utf16String> {
        let text = self.prompt.elapsed(id)?;
        self.prompt_timer = None;
        Some(text.into())
    }

    #[napi]
    pub fn finish_prompt(&mut self) -> Option<Utf16String> {
        self.prompt_timer = None;
        self.prompt.finish().map(Into::into)
    }

    #[napi]
    pub fn discard(&mut self) {
        self.discard_interactive();
        drop(self.finish_prompt());
    }
}

impl OfficeSessionOutput {
    fn stage_prompt_tasks(&mut self, message: bool, wire: &[u16]) -> Option<u32> {
        self.pending_task_line = None;
        if !message || self.background_tasks_stopped {
            return None;
        }
        let ticket = self.last_task_ticket.checked_add(1)?;
        self.last_task_ticket = ticket;
        self.pending_task_line = Some((ticket, wire.to_vec()));
        Some(ticket)
    }
}

fn schedule(timer: &mut Option<watch::Sender<()>>, ticket: OutputDeadline) -> OfficePaneDeadline {
    let (cancel, deadline) = OfficePaneDeadline::start(ticket.id, ticket.delay_ms);
    *timer = Some(cancel);
    deadline
}

#[cfg(test)]
mod tests {
    use super::{OfficeSessionOutput, PromptRun};

    #[test]
    fn a_finished_prompt_cannot_settle_the_next_prompt() {
        let mut runs = PromptRun::default();
        let (first, _) = runs.begin().unwrap();
        assert!(runs.begin().is_none());
        assert!(runs.take(first, true).is_none());
        assert!(runs.settle(first));
        assert!(!runs.settle(first));
        assert!(runs.begin().is_none());
        assert!(runs.take(first, true).is_some());
        let (second, _) = runs.begin().unwrap();
        assert!(!runs.settle(first));
        assert!(runs.take(first, false).is_none());
        assert!(runs.begin().is_none());
        assert!(runs.settle(second));
    }

    #[test]
    fn stop_rejects_only_the_original_prompt_result() {
        let mut output = OfficeSessionOutput::default();
        let (first, mut original) = output.prompt_run.begin().unwrap();
        output.cancel_prompt_run();
        assert_eq!(
            original.try_recv().unwrap().err().unwrap().reason,
            "Session stopped"
        );

        let (next, mut replacement) = output.prompt_run.begin().unwrap();
        assert!(output.settle_prompt_run(first, 0).is_none());
        assert!(!output.complete_prompt_run(first, Vec::new().into(), 0.0));
        assert!(matches!(
            replacement.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        assert!(output.settle_prompt_run(next, 0).is_some());
        let result: Vec<u16> = "next".encode_utf16().collect();
        assert!(output.complete_prompt_run(next, result.into(), 0.5));
        let outcome = replacement.try_recv().unwrap().ok().unwrap();
        assert_eq!(String::from_utf16_lossy(&outcome.result), "next");
        assert_eq!(outcome.cost, 0.5);
    }

    #[test]
    fn stale_output_cannot_be_selected_for_a_new_prompt() {
        let mut output = OfficeSessionOutput::default();
        let (first, _) = output.prompt_run.begin().unwrap();
        let result: Vec<u16> = r#"{"type":"result","result":"old"}"#.encode_utf16().collect();
        assert!(
            output
                .observe_prompt_line(first, result.clone().into())
                .is_some()
        );
        assert_eq!(output.settle_prompt_run(first, 1).unwrap().kind, "complete");
        assert!(output.prompt_run.take(first, true).is_some());
        output.clear_prompt_messages();
        let (second, _) = output.prompt_run.begin().unwrap();
        assert!(output.observe_prompt_line(first, result.into()).is_none());
        assert_eq!(output.settle_prompt_run(second, 0).unwrap().kind, "plain");
    }

    #[test]
    fn only_the_current_prompt_can_change_the_background_task_ledger() {
        let mut output = OfficeSessionOutput::default();
        let (first, _) = output.prompt_run.begin().unwrap();
        let start: Vec<u16> =
            r#"{"message":{"content":[{"type":"tool_use","name":"Task","id":"work"}]}}"#
                .encode_utf16()
                .collect();
        let old_ticket = output
            .observe_prompt_line(first, start.clone().into())
            .unwrap()
            .task_ticket
            .unwrap();
        output.settle_prompt_run(first, 0).unwrap();
        assert!(output.prompt_run.take(first, true).is_some());
        let (current, _) = output.prompt_run.begin().unwrap();
        let ticket = output
            .observe_prompt_line(current, start.clone().into())
            .unwrap()
            .task_ticket
            .unwrap();
        assert!(
            output
                .observe_prompt_tasks(first, old_ticket, 10.0)
                .is_none()
        );
        assert!(
            output
                .observe_prompt_tasks(current, old_ticket, 10.0)
                .is_none()
        );
        assert_eq!(output.background_task_stats().total, 0);
        assert_eq!(
            output
                .observe_prompt_tasks(current, ticket, 11.0)
                .unwrap()
                .tasks
                .len(),
            1
        );
        assert!(output.observe_prompt_tasks(current, ticket, 11.0).is_none());
        assert_eq!(output.background_task_stats().running, 1);
        let next = output
            .observe_prompt_line(current, start.into())
            .unwrap()
            .task_ticket
            .unwrap();
        output.stop_background_tasks();
        assert!(output.observe_prompt_tasks(current, next, 12.0).is_none());
        assert_eq!(output.background_task_stats().total, 0);
    }
}
