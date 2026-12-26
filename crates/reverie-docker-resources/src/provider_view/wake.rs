//! Fixed chat-wake effects inside the selected worker's tmux server.
use super::processes::{ClaudeProcesses, foreground_claude};
use super::{Hook, Input, Mode, Pane, REFUSED, Result, Scope};
use clap::ValueEnum;
use reverie_contracts::{
    boxed_provider::{DecisionSelection, GoalObservation, IdleEvidence, PlanActivity},
    docker_worker_selection::digest,
    provider_usage::{ScreenUsage, screen_usage},
};
use reverie_core::{
    assignment_goal::{self, Indicator, prompt::GoalInput},
    chat_delivery::WakePrompt,
    terminal_composer::{
        PromptEvidence, claude_background_composer, focused_prompt_evidence, glyph_for_mode,
        ready_for_wake,
    },
};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
mod tests;

const MAX_CAPTURE: usize = 1_048_576;
const APPLIED: &str = "reverie-wake-applied";
const REFUSED_EFFECT: &str = "reverie-wake-refused";
const FIELDS: [&str; 14] = [
    "pid",
    "session_id",
    "window_id",
    "pane_id",
    "pane_pid",
    "pane_dead",
    "pane_active",
    "window_active",
    "pane_in_mode",
    "cursor_x",
    "cursor_y",
    "pane_width",
    "pane_height",
    "pane_current_command",
];

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Provider {
    Claude,
    Codex,
}

impl Provider {
    fn command(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    fn glyph(self) -> Result<&'static str> {
        glyph_for_mode(&self.command().encode_utf16().collect::<Vec<_>>()).ok_or(REFUSED)
    }
}

pub(super) fn run(scope: &Scope, input: &Input, pane: &Pane) -> Result<String> {
    let provider = input.wake_provider.ok_or(REFUSED)?;
    if !matches!(
        (provider, scope.hooks),
        (Provider::Claude, Hook::Generation) | (Provider::Codex, Hook::None)
    ) {
        return Err(REFUSED);
    }
    let prompt = input
        .wake_prompt
        .as_deref()
        .and_then(WakePrompt::parse)
        .ok_or(REFUSED)?;
    let glyph = provider.glyph()?;
    let frame = Frame::read(scope, pane, provider);
    let outcome = match (input.mode, frame) {
        (Mode::WakeInspect, Ok(frame)) => match frame.evidence(prompt.as_str(), glyph) {
            PromptEvidence::Empty => "empty",
            PromptEvidence::Present => "present",
            PromptEvidence::Unverified => "unavailable",
        },
        (Mode::WakeInspect, Err(_)) => "unavailable",
        (Mode::WakeStage, Ok(frame)) => frame.issue(scope, prompt, glyph, Key::Stage),
        (Mode::WakeEnter, Ok(frame)) => frame.issue(scope, prompt, glyph, Key::Enter),
        _ => "refused",
    };
    Ok(json!({"version": 1, "purpose": "reverie-boxed-wake-v1", "outcome": outcome}).to_string())
}

pub(super) fn goal_inspect(
    scope: &Scope,
    pane: &Pane,
    billing: bool,
    idle: bool,
) -> Result<String> {
    if scope.hooks != Hook::Generation {
        return Err(REFUSED);
    }
    let frame = Frame::read(scope, pane, Provider::Claude)?;
    frame
        .goal(billing, idle)
        .ok_or(REFUSED)?
        .encode()
        .map_err(|_| REFUSED)
}

pub(super) fn plan_activity(scope: &Scope, pane: &Pane) -> Result<String> {
    let provider = match scope.hooks {
        Hook::Generation => Provider::Claude,
        Hook::None => Provider::Codex,
    };
    let frame = Frame::read(scope, pane, provider)?;
    frame
        .plan_activity(provider.glyph()?)
        .encode()
        .map_err(|_| REFUSED)
}

pub(super) fn decision(scope: &Scope, pane: &Pane) -> Result<String> {
    if scope.hooks != Hook::Generation {
        return Err(REFUSED);
    }
    let (frame, _) = Frame::read_claude_decision(scope, pane)?;
    DecisionSelection::encode(frame.claude_decision()?).map_err(|_| REFUSED)
}

pub(super) fn goal_write(scope: &Scope, input: &Input, pane: &Pane) -> Result<String> {
    if scope.hooks != Hook::Generation {
        return Err(REFUSED);
    }
    let prompt = input
        .goal_prompt
        .as_deref()
        .and_then(|line| {
            GoalInput::parse(
                line,
                input.goal_allow_extra,
                input.goal_clear_at,
                input.goal_replace_at,
                input.goal_resume_at,
            )
        })
        .ok_or(REFUSED)?;
    let glyph = Provider::Claude.glyph()?;
    let frame = Frame::read(scope, pane, Provider::Claude);
    let outcome = match (input.mode, frame) {
        (Mode::GoalComposer, Ok(frame)) => match frame.evidence(prompt.as_str(), glyph) {
            PromptEvidence::Empty => "empty",
            PromptEvidence::Present => "present",
            PromptEvidence::Unverified => "unavailable",
        },
        (Mode::GoalComposer, Err(_)) => "unavailable",
        (Mode::GoalStage, Ok(frame)) => frame.issue_goal(scope, prompt, Key::Stage),
        (Mode::GoalEnter, Ok(frame)) => frame.issue_goal(scope, prompt, Key::Enter),
        _ => "refused",
    };
    Ok(
        json!({"version": 1, "purpose": "reverie-boxed-goal-write-v1", "outcome": outcome})
            .to_string(),
    )
}

#[derive(Clone, Copy)]
enum Key {
    Stage,
    Enter,
}

impl Key {
    fn required(self) -> PromptEvidence {
        match self {
            Self::Stage => PromptEvidence::Empty,
            Self::Enter => PromptEvidence::Present,
        }
    }

    fn arguments(self, prompt: WakePrompt<'_>) -> String {
        match self {
            Self::Stage => format!("-l -- '{}'", prompt.as_str()),
            Self::Enter => "Enter".to_owned(),
        }
    }
}

pub(super) struct Frame {
    pub(super) guard: CaptureGuard,
    screen: String,
}

impl Frame {
    fn read(scope: &Scope, pane: &Pane, provider: Provider) -> Result<Self> {
        Self::read_matching(scope, pane, |command| command == provider.command())
    }

    pub(super) fn read_claude_decision(
        scope: &Scope,
        pane: &Pane,
    ) -> Result<(Self, ClaudeProcesses)> {
        let original = foreground_claude(pane.selection.pid, pane.start)?;
        let frame = Self::read_matching(scope, pane, |command| {
            command == "claude"
                || (original.launcher.is_some() && matches!(command, "bash" | "dash" | "sh"))
        })?;
        if foreground_claude(pane.selection.pid, pane.start)? != original {
            return Err(REFUSED);
        }
        Ok((frame, original))
    }

    fn read_matching(
        scope: &Scope,
        pane: &Pane,
        command_matches: impl FnOnce(&str) -> bool,
    ) -> Result<Self> {
        if scope.live_pane()? != *pane {
            return Err(REFUSED);
        }
        let format = FIELDS
            .iter()
            .map(|field| format!("#{{{field}}}"))
            .collect::<Vec<_>>()
            .join("|");
        let raw = scope.read_target(&format)?;
        let guard = CaptureGuard::parse(&raw, pane, command_matches)?;
        let output = scope.query(
            &["capture-pane", "-p", "-e", "-t", &pane.selection.pane],
            MAX_CAPTURE,
        )?;
        if !output.status.success() || !output.stderr.is_empty() {
            return Err(REFUSED);
        }
        if scope.live_pane()? != *pane || scope.read_target(&format)? != raw {
            return Err(REFUSED);
        }
        Ok(Self {
            guard,
            screen: output.stdout,
        })
    }

    pub(super) fn claude_decision(&self) -> Result<Option<DecisionSelection>> {
        Ok(super::decision::selection(
            &self.screen,
            Provider::Claude.glyph()?,
        ))
    }

    fn evidence(&self, prompt: &str, glyph: &str) -> PromptEvidence {
        focused_prompt_evidence(&self.screen, prompt, glyph, self.guard.cursor_row)
    }

    fn plan_activity(&self, glyph: &str) -> PlanActivity {
        if ready_for_wake(&self.screen, glyph)
            && self.evidence("", glyph) == PromptEvidence::Empty
            && !claude_background_composer(&self.screen)
        {
            PlanActivity::Idle
        } else {
            PlanActivity::Unconfirmed
        }
    }

    fn usage(&self) -> Option<ScreenUsage> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        let screen: Vec<_> = self.screen.encode_utf16().collect();
        Some(screen_usage(&screen, now.as_millis() as f64))
    }

    fn goal(&self, billing: bool, idle: bool) -> Option<GoalObservation> {
        let goal = assignment_goal::focused_indicator(&self.screen, self.guard.cursor_row)
            .and_then(GoalObservation::new);
        let usage = if billing { self.usage() } else { None };
        let goal = match (goal, usage) {
            (Some(goal), Some(usage)) => Some(goal.with_usage(usage)),
            (None, Some(usage)) => Some(GoalObservation::usage_only(usage)),
            (goal, None) => goal,
        }?;
        if idle
            && matches!(goal.indicator(), Some(Indicator::Active { .. }))
            && let Some(evidence) = self.idle_evidence()
        {
            return Some(goal.with_idle(evidence));
        }
        Some(goal)
    }

    fn idle_evidence(&self) -> Option<IdleEvidence> {
        // The focused status and composer occupy the rows below the transcript.
        // An advancing goal timer does not mean the pane has started a turn.
        let transcript = self
            .screen
            .lines()
            .take(self.guard.cursor_row.checked_sub(2)?)
            .collect::<Vec<_>>()
            .join("\n");
        let activity = digest(&json!(transcript).to_string()).ok()?;
        IdleEvidence::new(activity, claude_background_composer(&self.screen))
    }

    fn issue(&self, scope: &Scope, prompt: WakePrompt<'_>, glyph: &str, key: Key) -> &'static str {
        if self.evidence(prompt.as_str(), glyph) != key.required()
            || !ready_for_wake(&self.screen, glyph)
        {
            return "refused";
        }
        self.emit_keys(scope, &key.arguments(prompt))
    }

    fn issue_goal(&self, scope: &Scope, prompt: GoalInput<'_>, key: Key) -> &'static str {
        let expected = match key {
            Key::Stage => "",
            Key::Enter => prompt.as_str(),
        };
        let indicator =
            assignment_goal::focused_indicator_for(&self.screen, self.guard.cursor_row, expected);
        if !self.goal_allowed(prompt, indicator) {
            return "refused";
        }
        let keys = match key {
            Key::Stage => literal_keys(prompt.as_str()),
            Key::Enter => "Enter".to_owned(),
        };
        self.emit_keys(scope, &keys)
    }

    fn goal_allowed(&self, prompt: GoalInput<'_>, indicator: Option<Indicator>) -> bool {
        match prompt {
            GoalInput::Start { allow_extra, .. } => {
                indicator == Some(Indicator::Absent)
                    && (allow_extra || self.usage() == Some(ScreenUsage::Clear))
            }
            GoalInput::Replace {
                started_at,
                allow_extra,
                ..
            }
            | GoalInput::Resume {
                started_at,
                allow_extra,
                ..
            } => {
                owns_goal(indicator, started_at)
                    && (allow_extra || self.usage() == Some(ScreenUsage::Clear))
            }
            GoalInput::Clear { started_at } => owns_goal(indicator, started_at),
        }
    }

    fn emit_keys(&self, scope: &Scope, keys: &str) -> &'static str {
        let action = format!(
            "send-keys -t {} {keys} ; display-message -p {APPLIED}",
            self.guard.values[3]
        );
        let result = scope.query(
            &[
                "if-shell",
                "-F",
                "-t",
                &format!("{}:", scope.target),
                &self.guard.condition(),
                &action,
                &format!("display-message -p {REFUSED_EFFECT}"),
            ],
            4096,
        );
        effect_outcome(result)
    }
}

fn owns_goal(indicator: Option<Indicator>, started_at: u64) -> bool {
    now_ms().is_some_and(|now| indicator.is_some_and(|goal| goal.covers_start(now, started_at)))
}

fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

fn literal_keys(prompt: &str) -> String {
    use std::fmt::Write as _;

    // tmux evaluates this branch as a command list. Only hex byte arguments
    // cross that grammar, including when the Board title contains quotes.
    let mut keys = String::from("-H");
    for byte in prompt.bytes() {
        let _ = write!(keys, " {byte:02x}");
    }
    keys
}

fn effect_outcome(result: Result<super::command::Output>) -> &'static str {
    match result {
        Ok(output) if output.status.success() && output.stderr.is_empty() => {
            match output.stdout.strip_suffix('\n') {
                Some(APPLIED) => "issued",
                Some(REFUSED_EFFECT) => "refused",
                _ => "uncertain",
            }
        }
        _ => "uncertain",
    }
}

#[derive(Eq, PartialEq)]
pub(super) struct CaptureGuard {
    values: [String; FIELDS.len()],
    cursor_row: usize,
}

impl CaptureGuard {
    fn parse(raw: &str, pane: &Pane, command_matches: impl FnOnce(&str) -> bool) -> Result<Self> {
        let values: [String; FIELDS.len()] = raw
            .strip_suffix('\n')
            .ok_or(REFUSED)?
            .split('|')
            .map(str::to_owned)
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| REFUSED)?;
        verify_selection(&values, pane, command_matches)?;
        let x = number(&values[9]).ok_or(REFUSED)?;
        let y = number(&values[10]).ok_or(REFUSED)?;
        if x >= number(&values[11]).ok_or(REFUSED)? || y >= number(&values[12]).ok_or(REFUSED)? {
            return Err(REFUSED);
        }
        Ok(Self {
            values,
            cursor_row: y,
        })
    }

    pub(super) fn session_reference(&self) -> &str {
        &self.values[1]
    }

    pub(super) fn condition(&self) -> String {
        let comparisons = FIELDS
            .iter()
            .zip(&self.values)
            .map(|(field, value)| format!("#{{==:#{{{field}}},{value}}}"))
            .collect::<Vec<_>>();
        all(&comparisons)
    }
}

pub(super) fn all(comparisons: &[String]) -> String {
    match comparisons {
        [] => "0".into(),
        [only] => only.clone(),
        _ => {
            let (left, right) = comparisons.split_at(comparisons.len() / 2);
            format!("#{{&&:{},{}}}", all(left), all(right))
        }
    }
}

fn verify_selection(
    values: &[String; FIELDS.len()],
    pane: &Pane,
    command_matches: impl FnOnce(&str) -> bool,
) -> Result<()> {
    let [
        server,
        session,
        window,
        pane_id,
        pid,
        dead,
        active,
        selected,
        in_mode,
        ..,
        command,
    ] = values;
    if number(server).is_none_or(|pid| pid == 0)
        || !reference(session, '$')
        || !reference(window, '@')
        || pane_id != &pane.selection.pane
    {
        return Err(REFUSED);
    }
    if pid != &pane.selection.pid.to_string() || dead != "0" || active != "1" || selected != "1" {
        return Err(REFUSED);
    }
    if in_mode != "0" || !command_matches(command) {
        return Err(REFUSED);
    }
    Ok(())
}

pub(super) fn reference(value: &str, prefix: char) -> bool {
    value.strip_prefix(prefix).and_then(number).is_some()
}

fn number(value: &str) -> Option<usize> {
    if value.is_empty() || value.len() > 10 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}
