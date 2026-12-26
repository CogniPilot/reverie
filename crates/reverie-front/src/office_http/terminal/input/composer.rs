use super::{
    BufferName, Dispatch, HELD, InputOutcome, LiveRegistration, Office, Problem, Reservation,
    Selection, SettledEffect, StagedInput, TYPED_UNSENT,
};
use reverie_core::terminal_composer::{
    PromptEvidence, focused_prompt_evidence, glyph_for_mode, ready_for_wake,
    verification::{Decision, Outcome, SubmitCheck},
};
use reverie_host::tmux_observation::office_socket_name;
use std::time::Duration;

pub(super) const DRAFT_UNSAFE: Problem = Problem::new(
    409,
    "The registered Claude or Codex composer must be empty and focused. Nothing was typed",
);
pub(super) const IDLE_UNSAFE: Problem = Problem::new(
    409,
    "The registered terminal must be idle with a focused, empty composer. Nothing was typed",
);

pub(super) struct Submission {
    selected: Selection,
    pane: LiveRegistration,
    buffer: BufferName,
    text: String,
    idle_only: bool,
}

impl Submission {
    pub(super) fn new(
        selected: Selection,
        pane: LiveRegistration,
        buffer: BufferName,
        text: String,
        idle_only: bool,
    ) -> Self {
        Self {
            selected,
            pane,
            buffer,
            text,
            idle_only,
        }
    }

    fn glyph(&self) -> Option<&'static str> {
        glyph_for_mode(self.selected.mode()?)
    }
}

impl Office {
    pub(super) async fn stage_submission(
        &self,
        id: &str,
        token: Option<&str>,
        submission: &Submission,
    ) -> InputOutcome {
        self.write_composer_input(
            id,
            token,
            submission,
            PromptEvidence::Empty,
            StagedInput::Composer {
                buffer: submission.buffer.clone(),
                text: submission.text.clone(),
            },
            None,
        )
        .await
    }

    pub(super) async fn verify_submission(
        &self,
        id: String,
        token: Option<&str>,
        submission: Submission,
        reservation: Reservation,
        dispatch: Option<&Dispatch>,
    ) -> Result<(), Problem> {
        match self
            .submission_outcome(&id, token, &submission, dispatch)
            .await
        {
            Some(SettledEffect::TypedUnsent) => {
                self.settle_terminal_input(id, reservation, SettledEffect::TypedUnsent)
                    .await?;
                Err(TYPED_UNSENT)
            }
            Some(SettledEffect::Confirmed) => {
                self.settle_terminal_input(id, reservation, SettledEffect::Confirmed)
                    .await
            }
            _ => Err(HELD),
        }
    }

    async fn submission_outcome(
        &self,
        id: &str,
        token: Option<&str>,
        submission: &Submission,
        dispatch: Option<&Dispatch>,
    ) -> Option<SettledEffect> {
        let mut check = SubmitCheck::default();
        let mut entered = false;
        while let Some(delay) = check.next_delay_ms() {
            tokio::time::sleep(Duration::from_millis(u64::from(delay))).await;
            if !self
                .same_input_pane(id, &submission.selected, &submission.pane, token)
                .await
            {
                return None;
            }
            let evidence = self
                .submission_screen(submission)
                .await
                .map_or(PromptEvidence::Unverified, |screen| {
                    screen.evidence(submission)
                });
            if let Some(Decision::Finish { outcome, .. }) = check.observe(evidence) {
                return (entered
                    && outcome == Outcome::Submitted
                    && self
                        .same_input_pane(id, &submission.selected, &submission.pane, token)
                        .await)
                    .then_some(SettledEffect::Confirmed);
            }
            if !check.begin_enter() {
                return None;
            }
            match self.enter_submission(id, token, submission, dispatch).await {
                InputOutcome::Applied => entered = true,
                InputOutcome::Refused if !entered => {
                    return self
                        .still_has_original_text(id, token, submission)
                        .await
                        .then_some(SettledEffect::TypedUnsent);
                }
                _ => return None,
            }
            check.enter_finished();
        }
        None
    }

    async fn still_has_original_text(
        &self,
        id: &str,
        token: Option<&str>,
        submission: &Submission,
    ) -> bool {
        self.submission_screen(submission)
            .await
            .is_some_and(|screen| screen.evidence(submission) == PromptEvidence::Present)
            && self
                .same_input_pane(id, &submission.selected, &submission.pane, token)
                .await
    }

    async fn enter_submission(
        &self,
        id: &str,
        token: Option<&str>,
        submission: &Submission,
        dispatch: Option<&Dispatch>,
    ) -> InputOutcome {
        // A carriage return uses the original revocable buffer. A retiring
        // Office can leave a queued paste, so recovery revokes its payload.
        self.write_composer_input(
            id,
            token,
            submission,
            PromptEvidence::Present,
            StagedInput::Raw {
                buffer: submission.buffer.clone(),
                text: "\r".to_owned(),
            },
            dispatch,
        )
        .await
    }

    async fn write_composer_input(
        &self,
        id: &str,
        token: Option<&str>,
        submission: &Submission,
        required: PromptEvidence,
        input: StagedInput,
        dispatch: Option<&Dispatch>,
    ) -> InputOutcome {
        let (text, mut paste) = input.into_paste();
        paste.dispatch = dispatch.cloned();
        let mut ready = false;
        if self
            .stage_input(&submission.pane, paste.buffer.clone(), text)
            .await
            && let Some(screen) = self.submission_screen(submission).await
            && screen.evidence(submission) == required
            && (!submission.idle_only || ready_for_wake(&screen.text, screen.glyph))
        {
            ready = true;
            if submission.idle_only {
                paste.composer = Some(screen.geometry);
            }
        }
        self.dispatch_staged_input(
            id,
            &submission.selected,
            &submission.pane,
            token,
            paste,
            ready,
        )
        .await
    }

    async fn submission_screen(&self, submission: &Submission) -> Option<SubmissionScreen> {
        let glyph = submission.glyph()?;
        let frame = self
            .terminals
            .captures
            .composer_screen(&office_socket_name(), &submission.pane.pane)
            .await?;
        Some(SubmissionScreen {
            glyph,
            text: frame.text,
            geometry: frame.geometry?,
        })
    }
}

struct SubmissionScreen {
    glyph: &'static str,
    text: String,
    geometry: reverie_contracts::tmux_panes::PaneGeometry,
}

impl SubmissionScreen {
    fn evidence(&self, submission: &Submission) -> PromptEvidence {
        focused_prompt_evidence(
            &self.text,
            &submission.text,
            self.glyph,
            self.geometry.cursor_y as usize,
        )
    }
}
