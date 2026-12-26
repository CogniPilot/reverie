//! Fixed in-laptop observations and attachment to an already-running provider.
mod command;
mod custody;
mod decision;
mod fresh;
mod presence;
mod processes;
mod recovery;
mod wake;
mod work;

use crate::error::{Error, Result};
use clap::{Args, ValueEnum};
use reverie_contracts::boxed_provider::{NO_TOOLS, Namespace};
use reverie_core::{
    ids::{NativeOperationId, ProfileSessionId},
    provider_hooks::Generation,
};
use serde_json::{Value, json};
use std::{os::unix::process::CommandExt, process::Command};

const REFUSED: Error = Error::Refused("BOXED_PROVIDER_VIEW_UNAVAILABLE");

#[derive(Clone, Copy, Eq, PartialEq, ValueEnum)]
enum Mode {
    Presence,
    Observe,
    Attach,
    Work,
    PlanActivity,
    Decision,
    RecoveryDecision,
    RecoveryStop,
    RecoveryStopped,
    RecoveryStart,
    RecoveryStarted,
    RecoveryRelease,
    RecoveryReleased,
    WakeStage,
    WakeEnter,
    WakeInspect,
    GoalInspect,
    GoalComposer,
    GoalStage,
    GoalEnter,
}

impl Mode {
    fn is_wake(self) -> bool {
        matches!(self, Self::WakeStage | Self::WakeEnter | Self::WakeInspect)
    }

    fn writes_goal(self) -> bool {
        matches!(self, Self::GoalStage | Self::GoalEnter | Self::GoalComposer)
    }

    fn is_recovery(self) -> bool {
        matches!(
            self,
            Self::RecoveryStop
                | Self::RecoveryStopped
                | Self::RecoveryStart
                | Self::RecoveryStarted
                | Self::RecoveryRelease
                | Self::RecoveryReleased
        )
    }

    fn uses_recovery_generation(self) -> bool {
        matches!(
            self,
            Self::RecoveryStart
                | Self::RecoveryStarted
                | Self::RecoveryRelease
                | Self::RecoveryReleased
        )
    }
}

#[derive(Clone, Copy, Eq, PartialEq, ValueEnum)]
enum Hook {
    None,
    Generation,
}

#[derive(Clone, Copy, ValueEnum)]
enum RuntimeNamespace {
    #[value(name = "session-v1")]
    Session,
}

#[derive(Args)]
pub(crate) struct Input {
    #[arg(long)]
    runtime_namespace: Option<RuntimeNamespace>,
    #[arg(value_enum)]
    mode: Mode,
    session: String,
    operation: String,
    #[arg(value_enum)]
    hooks: Hook,
    pane: Option<String>,
    pid: Option<String>,
    start_ticks: Option<String>,
    generation: Option<String>,
    #[arg(long)]
    recovery_attempt: Option<String>,
    #[arg(long)]
    recovery_selection: Option<String>,
    #[arg(long)]
    recovery_generation: Option<String>,
    #[arg(long)]
    recovery_launch: Option<String>,
    #[arg(long)]
    recovery_adopted: Option<String>,
    #[arg(long, value_enum)]
    wake_provider: Option<wake::Provider>,
    #[arg(long)]
    wake_prompt: Option<String>,
    #[arg(long)]
    goal_billing: bool,
    #[arg(long)]
    goal_idle: bool,
    #[arg(long)]
    goal_prompt: Option<String>,
    #[arg(long)]
    goal_allow_extra: bool,
    #[arg(long)]
    goal_clear_at: Option<u64>,
    #[arg(long)]
    goal_replace_at: Option<u64>,
    #[arg(long)]
    goal_resume_at: Option<u64>,
}

pub(crate) fn run(input: Input) -> Result<String> {
    let scope = Scope::new(&input)?;
    let expected = expected_pane(&input)?;
    if !input.mode.is_recovery()
        && (input.recovery_attempt.is_some() || input.recovery_selection.is_some())
    {
        return Err(REFUSED);
    }
    if !input.mode.uses_recovery_generation()
        && (input.recovery_generation.is_some()
            || input.recovery_launch.is_some()
            || input.recovery_adopted.is_some())
    {
        return Err(REFUSED);
    }
    if !input.mode.is_wake() && (input.wake_provider.is_some() || input.wake_prompt.is_some()) {
        return Err(REFUSED);
    }
    if (input.goal_billing || input.goal_idle) && input.mode != Mode::GoalInspect {
        return Err(REFUSED);
    }
    if !input.mode.writes_goal()
        && (input.goal_prompt.is_some()
            || input.goal_allow_extra
            || input.goal_clear_at.is_some()
            || input.goal_replace_at.is_some()
            || input.goal_resume_at.is_some())
    {
        return Err(REFUSED);
    }
    if !custody::shipped_tools()? {
        return if input.mode == Mode::Presence {
            Ok(NO_TOOLS.trim_end_matches('\n').to_owned())
        } else {
            Err(REFUSED)
        };
    }
    custody::validate_proc()?;
    match input.mode {
        Mode::Presence => presence::observe(&scope),
        Mode::Work => work::report(&scope),
        Mode::Observe => Ok(scope.live_pane()?.json().to_string()),
        Mode::PlanActivity => wake::plan_activity(&scope, &expected.ok_or(REFUSED)?),
        Mode::Decision => wake::decision(&scope, &expected.ok_or(REFUSED)?),
        Mode::RecoveryDecision => recovery::ready(&scope, &expected.ok_or(REFUSED)?),
        Mode::RecoveryStop | Mode::RecoveryStopped => {
            recovery::run(&scope, &input, &expected.ok_or(REFUSED)?)
        }
        Mode::RecoveryStart
        | Mode::RecoveryStarted
        | Mode::RecoveryRelease
        | Mode::RecoveryReleased => fresh::run(&scope, &input, &expected.ok_or(REFUSED)?),
        Mode::Attach => {
            if expected.as_ref() != Some(&scope.live_pane()?) {
                return Err(REFUSED);
            }
            Err(scope.attach().exec().into())
        }
        Mode::WakeStage | Mode::WakeEnter | Mode::WakeInspect => {
            wake::run(&scope, &input, &expected.ok_or(REFUSED)?)
        }
        Mode::GoalInspect => wake::goal_inspect(
            &scope,
            &expected.ok_or(REFUSED)?,
            input.goal_billing,
            input.goal_idle,
        ),
        Mode::GoalComposer | Mode::GoalStage | Mode::GoalEnter => {
            wake::goal_write(&scope, &input, &expected.ok_or(REFUSED)?)
        }
    }
}

pub(crate) fn probe_tools() -> Result<String> {
    let input = Input {
        runtime_namespace: None,
        mode: Mode::Presence,
        session: "00000000-0000-4000-8000-000000000001".to_owned(),
        operation: "00000000-0000-4000-8000-000000000002".to_owned(),
        hooks: Hook::None,
        pane: None,
        pid: None,
        start_ticks: None,
        generation: None,
        recovery_attempt: None,
        recovery_selection: None,
        recovery_generation: None,
        recovery_launch: None,
        recovery_adopted: None,
        wake_provider: None,
        wake_prompt: None,
        goal_billing: false,
        goal_idle: false,
        goal_prompt: None,
        goal_allow_extra: false,
        goal_clear_at: None,
        goal_replace_at: None,
        goal_resume_at: None,
    };
    let (status, output) = match run(input) {
        Ok(output) => (0, format!("{output}\n")),
        Err(_) => (1, String::new()),
    };
    let tmux = if custody::shipped_tools()? && custody::validate_proc().is_ok() {
        command::read(command::tmux().arg("-V"), 4096).ok()
    } else {
        None
    };
    Ok(json!({
        "version": 1,
        "purpose": "reverie-worker-tools-probe-v1",
        "presence": {"status": status, "output": output.chars().take(128).collect::<String>(), "failed": false},
        "tmux": {
            "status": tmux.as_ref().and_then(|value| value.status.code()),
            "output": tmux.as_ref().map_or_else(String::new, |value| value.stdout.chars().take(128).collect()),
            "failed": tmux.is_none(),
            "missing": false,
        },
    }).to_string())
}

pub(crate) fn observe_init(files: &mut crate::files::Files) -> Result<String> {
    custody::validate_proc()?;
    custody::validate_running_helper()?;
    let start = files.init_birth()?;
    if start != files.init_birth()? {
        return Err(REFUSED);
    }
    custody::validate_running_helper()?;
    Ok(json!({"startTicks": start.to_string()}).to_string())
}

fn expected_pane(input: &Input) -> Result<Option<Pane>> {
    let takes_pane = matches!(
        input.mode,
        Mode::Attach
            | Mode::GoalInspect
            | Mode::PlanActivity
            | Mode::Decision
            | Mode::RecoveryDecision
    ) || input.mode.is_wake()
        || input.mode.is_recovery()
        || input.mode.writes_goal();
    match (
        &input.pane,
        &input.pid,
        &input.start_ticks,
        &input.generation,
    ) {
        (None, None, None, None) if !takes_pane => Ok(None),
        (Some(pane), Some(pid), Some(start), Some(generation)) if takes_pane => {
            let hooks = match input.hooks {
                Hook::None if generation.is_empty() => None,
                Hook::Generation => Some(Generation::parse(generation.clone()).ok_or(REFUSED)?),
                Hook::None => return Err(REFUSED),
            };
            Ok(Some(Pane {
                selection: Selection {
                    pane: pane_id(pane)?,
                    pid: pane_pid(pid)?,
                    hooks,
                },
                start: positive_decimal(start)?,
            }))
        }
        _ => Err(REFUSED),
    }
}

struct Scope {
    session: ProfileSessionId,
    operation: NativeOperationId,
    socket: String,
    target: String,
    hooks: Hook,
}

impl Scope {
    fn new(input: &Input) -> Result<Self> {
        let session = ProfileSessionId::parse(&input.session).map_err(|_| REFUSED)?;
        let operation = NativeOperationId::parse(&input.operation).map_err(|_| REFUSED)?;
        let namespace = match input.runtime_namespace {
            Some(RuntimeNamespace::Session) => Namespace::Session,
            None => Namespace::Shared,
        };
        let socket = namespace.socket_label(&session);
        let target = format!("=reverie-dkr-{session}");
        Ok(Self {
            session,
            operation,
            socket,
            target,
            hooks: input.hooks,
        })
    }

    fn query(&self, args: &[&str], cap: usize) -> Result<command::Output> {
        command::read(
            command::tmux()
                .args(["-N", "-f", "/dev/null", "-L", &self.socket])
                .args(args),
            cap,
        )
    }

    fn attach(&self) -> Command {
        let mut cmd = command::tmux();
        cmd.args([
            "-u",
            "-N",
            "-f",
            "/dev/null",
            "-L",
            &self.socket,
            "attach-session",
            "-t",
            &self.target,
        ]);
        cmd
    }

    fn display_process(&self, args: &[&str]) -> Result<Option<String>> {
        let mut arguments = vec!["display-message", "-p"];
        arguments.extend_from_slice(args);
        let output = self.query(&arguments, 4096)?;
        Ok(output.status.success().then_some(output.stdout))
    }

    fn read_target(&self, format: &str) -> Result<String> {
        self.display_process(&["-t", &format!("{}:", self.target), format])?
            .ok_or(REFUSED)
    }

    fn env(&self, name: &str, optional: bool, global: bool) -> Result<Option<String>> {
        let args = if global {
            vec!["show-environment", "-g", name]
        } else {
            vec!["show-environment", "-t", self.target.as_str(), name]
        };
        let output = self.query(&args, 4096)?;
        match output.status.code() {
            Some(0) => Ok(Some(output.stdout)),
            Some(1) if optional => Ok(None),
            _ => Err(REFUSED),
        }
    }

    fn verify_binding(&self) -> Result<()> {
        if self
            .env("REVERIE_DOCKER_OPERATION_ID", false, false)?
            .as_deref()
            != Some(&format!(
                "REVERIE_DOCKER_OPERATION_ID={}\n",
                self.operation.as_str()
            ))
            || self.env("REVERIE_SESSION_ID", false, false)?.as_deref()
                != Some(&format!("REVERIE_SESSION_ID={}\n", self.session))
        {
            return Err(REFUSED);
        }
        Ok(())
    }

    fn provider_generation(&self) -> Result<Option<Generation>> {
        if self.hooks == Hook::None {
            return Ok(None);
        }
        let current = match self.env("REVERIE_HOOK_GENERATION", true, false)? {
            Some(value) => value,
            None => self
                .env("REVERIE_HOOK_GENERATION", false, true)?
                .ok_or(REFUSED)?,
        };
        let generation = current
            .strip_prefix("REVERIE_HOOK_GENERATION=")
            .and_then(|value| value.strip_suffix('\n'))
            .ok_or(REFUSED)?;
        Ok(Some(
            Generation::parse(generation.to_owned()).ok_or(REFUSED)?,
        ))
    }

    fn select(&self) -> Result<Selection> {
        let raw = self.read_target("#{pane_id} #{pane_dead} #{pane_pid}")?;
        let raw = raw.strip_suffix('\n').ok_or(REFUSED)?;
        let (pane, pid) = raw.split_once(" 0 ").ok_or(REFUSED)?;
        self.verify_binding()?;
        Ok(Selection {
            pane: pane_id(pane)?,
            pid: pane_pid(pid)?,
            hooks: self.provider_generation()?,
        })
    }

    fn live_pane(&self) -> Result<Pane> {
        if custody::checked_socket(&self.socket)?.is_none() {
            return Err(REFUSED);
        }
        let first = self.select()?;
        let start = processes::birth(first.pid)?;
        let second = self.select()?;
        if first != second || start != processes::birth(second.pid)? {
            return Err(REFUSED);
        }
        Ok(Pane {
            selection: second,
            start,
        })
    }
}

#[derive(Eq, PartialEq)]
struct Selection {
    pane: String,
    pid: i32,
    hooks: Option<Generation>,
}

#[derive(Eq, PartialEq)]
struct Pane {
    selection: Selection,
    start: u64,
}

impl Pane {
    fn json(&self) -> Value {
        let hooks = self.selection.hooks.as_ref().map_or_else(
            || json!({"kind": "none"}),
            |generation| json!({"kind": "generation", "generation": generation.as_str()}),
        );
        json!({
            "paneId": self.selection.pane,
            "panePid": self.selection.pid,
            "paneStartTicks": self.start.to_string(),
            "hooks": hooks,
        })
    }
}

fn pane_id(value: &str) -> Result<String> {
    let digits = value.strip_prefix('%').ok_or(REFUSED)?;
    if !(1..=10).contains(&digits.len()) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(REFUSED);
    }
    Ok(value.to_owned())
}

fn positive_decimal(value: &str) -> Result<u64> {
    if value.is_empty()
        || value.starts_with('0')
        || !value.as_bytes().iter().all(u8::is_ascii_digit)
    {
        return Err(REFUSED);
    }
    value.parse().map_err(|_| REFUSED)
}

fn pane_pid(value: &str) -> Result<i32> {
    i32::try_from(positive_decimal(value)?).map_err(|_| REFUSED)
}
