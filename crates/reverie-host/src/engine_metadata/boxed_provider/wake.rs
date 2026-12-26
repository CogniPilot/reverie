//! The installed Office's closed wake transport. It owns no chat policy.
use super::{
    BoxedProviderTarget, CancellationToken, HOST, LiveBoxedProvider, PackagedBoxedObserver, Result,
    installed_bootstrap,
};
use crate::captured_client::{CapturedClient, Policy};
use reverie_contracts::{
    boxed_provider::{ENVIRONMENT, GoalObservation, HookMode, Hooks, PROGRAM, Pane},
    docker_worker_source::StockProvider,
};
use reverie_core::{assignment_goal::prompt::GoalInput, chat_delivery::WakePrompt};
use serde::Deserialize;
use std::{
    ffi::OsString,
    time::{Duration, Instant},
};

pub struct BoxedWake {
    observer: PackagedBoxedObserver,
    effects: CapturedClient,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum WakeStep {
    Inspect,
    Stage,
    Enter,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum WakeResult {
    Empty,
    Present,
    Issued,
    Refused,
    Unavailable,
    Uncertain,
}

pub struct WakeScope<'a> {
    pub target: &'a BoxedProviderTarget,
    pub original: &'a LiveBoxedProvider,
    pub provider: StockProvider,
    pub deadline: Instant,
    pub cancellation: &'a CancellationToken,
}

#[derive(Clone, Copy, Default)]
pub struct GoalRead {
    pub billing: bool,
    pub idle: bool,
}

impl BoxedWake {
    pub fn open() -> Result<Self> {
        Ok(Self {
            observer: PackagedBoxedObserver::open()?,
            effects: CapturedClient::new(installed_bootstrap()?.into_command()),
        })
    }

    pub fn observe(
        &self,
        target: &BoxedProviderTarget,
        deadline: Instant,
        cancellation: &CancellationToken,
        current: impl Fn() -> bool,
    ) -> Result<LiveBoxedProvider> {
        self.observer
            .observe(target, deadline, cancellation, current)
    }

    pub fn goal_observation(
        &self,
        target: &BoxedProviderTarget,
        deadline: Instant,
        cancellation: &CancellationToken,
        options: GoalRead,
        current: impl Fn() -> bool,
    ) -> Option<(LiveBoxedProvider, GoalObservation)> {
        if target.probe.hooks != HookMode::Generation {
            return None;
        }
        let (provider, observation) = self
            .observer
            .read_during_observation(target, deadline, cancellation, &current, |pane| {
                read_goal(options, &current, |query| {
                    self.inspect_goal(target, pane, deadline, cancellation, query)
                })
            })
            .ok()?;
        Some((provider, observation?))
    }

    fn inspect_goal(
        &self,
        target: &BoxedProviderTarget,
        pane: &Pane,
        deadline: Instant,
        cancellation: &CancellationToken,
        options: GoalRead,
    ) -> Option<GoalObservation> {
        let mut arguments = probe_arguments(target, pane, "goal-inspect");
        if options.billing {
            arguments.push("--goal-billing".into());
        }
        if options.idle {
            arguments.push("--goal-idle".into());
        }
        let reply = self
            .effects
            .run(
                arguments,
                deadline,
                cancellation,
                Policy {
                    maximum: Duration::from_secs(3),
                    maximum_output: 1024,
                    successful_exit: true,
                },
            )
            .ok()?;
        if !reply.stderr.is_empty() {
            return None;
        }
        GoalObservation::decode(&reply.stdout)
    }

    pub fn run(
        &self,
        scope: &WakeScope<'_>,
        step: WakeStep,
        prompt: WakePrompt<'_>,
        current: impl Fn() -> bool,
    ) -> WakeResult {
        let Some(arguments) = scope.arguments(step, prompt) else {
            return step.unissued();
        };
        self.issue(scope, step, arguments, "reverie-boxed-wake-v1", current)
    }

    pub fn run_goal(
        &self,
        scope: &WakeScope<'_>,
        step: WakeStep,
        prompt: GoalInput<'_>,
        current: impl Fn() -> bool,
    ) -> WakeResult {
        if scope.provider != StockProvider::Claude
            || scope.target.probe.hooks != HookMode::Generation
        {
            return step.unissued();
        }
        let mode = match step {
            WakeStep::Inspect => "goal-composer",
            WakeStep::Stage => "goal-stage",
            WakeStep::Enter => "goal-enter",
        };
        let mut arguments = probe_arguments(scope.target, &scope.original.pane, mode);
        arguments.extend(["--goal-prompt", prompt.as_str()].map(OsString::from));
        let allow_extra = match prompt {
            GoalInput::Start { allow_extra, .. } => allow_extra,
            GoalInput::Replace {
                started_at,
                allow_extra,
                ..
            } => {
                arguments.extend(["--goal-replace-at".into(), started_at.to_string().into()]);
                allow_extra
            }
            GoalInput::Resume {
                started_at,
                allow_extra,
            } => {
                arguments.extend(["--goal-resume-at".into(), started_at.to_string().into()]);
                allow_extra
            }
            GoalInput::Clear { started_at } => {
                arguments.extend(["--goal-clear-at".into(), started_at.to_string().into()]);
                false
            }
        };
        if allow_extra {
            arguments.push("--goal-allow-extra".into());
        }
        self.issue(
            scope,
            step,
            arguments,
            "reverie-boxed-goal-write-v1",
            current,
        )
    }

    fn issue(
        &self,
        scope: &WakeScope<'_>,
        step: WakeStep,
        arguments: Vec<OsString>,
        purpose: &str,
        current: impl Fn() -> bool,
    ) -> WakeResult {
        if self
            .observe(scope.target, scope.deadline, scope.cancellation, &current)
            .as_ref()
            .ok()
            != Some(scope.original)
            || !current()
        {
            return step.unissued();
        }
        let reply = self.effects.run(
            arguments,
            scope.deadline,
            scope.cancellation,
            Policy {
                maximum: Duration::from_secs(3),
                maximum_output: 1024,
                successful_exit: true,
            },
        );
        reply
            .ok()
            .filter(|reply| reply.stderr.is_empty())
            .and_then(|reply| step.decode(&reply.stdout, purpose))
            .filter(|_| current())
            .unwrap_or_else(|| step.unknown())
    }

    pub fn close(&self, deadline: Instant) -> Result<()> {
        let effects = self.effects.close(deadline).map_err(Into::into);
        self.observer.close(deadline).and(effects)
    }
}

fn read_goal(
    options: GoalRead,
    current: impl Fn() -> bool,
    read: impl Fn(GoalRead) -> Option<GoalObservation>,
) -> Option<GoalObservation> {
    if let Some(goal) = read(options) {
        return Some(goal);
    }
    // An older worker can still report billing or an indicator by itself.
    if options.idle
        && current()
        && let Some(goal) = read(GoalRead {
            idle: false,
            ..options
        })
    {
        return Some(goal);
    }
    if options.billing && current() {
        return read(GoalRead::default());
    }
    None
}

impl WakeScope<'_> {
    fn arguments(&self, step: WakeStep, prompt: WakePrompt<'_>) -> Option<Vec<OsString>> {
        let mode = match self.provider {
            StockProvider::Claude => "claude",
            StockProvider::Codex => "codex",
            StockProvider::OpenCode => return None,
        };
        let target = self.target;
        if self.provider.hooks() != target.probe.hooks {
            return None;
        }
        let mut args = probe_arguments(target, &self.original.pane, step.argument());
        args.extend(
            ["--wake-provider", mode, "--wake-prompt", prompt.as_str()].map(OsString::from),
        );
        Some(args)
    }
}

fn probe_arguments(target: &BoxedProviderTarget, pane: &Pane, mode: &str) -> Vec<OsString> {
    let generation = match &pane.hooks {
        Hooks::None => "",
        Hooks::Generation(generation) => generation.as_str(),
    };
    let pid = pane.pid.to_string();
    let mut args = vec!["--host", HOST, "exec"];
    args.extend(ENVIRONMENT.iter().flat_map(|value| ["--env", value]));
    args.extend([target.container.as_str(), PROGRAM, "provider-view"]);
    args.extend(target.probe.namespace.argument());
    args.extend([
        mode,
        target.probe.session.as_str(),
        target.probe.operation.as_str(),
        target.probe.hooks.as_str(),
        &pane.id,
        &pid,
        &pane.start_ticks,
        generation,
    ]);
    args.into_iter().map(OsString::from).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    version: u8,
    purpose: String,
    outcome: WakeResult,
}

impl WakeStep {
    fn argument(self) -> &'static str {
        match self {
            Self::Inspect => "wake-inspect",
            Self::Stage => "wake-stage",
            Self::Enter => "wake-enter",
        }
    }

    fn unissued(self) -> WakeResult {
        if self == Self::Inspect {
            WakeResult::Unavailable
        } else {
            WakeResult::Refused
        }
    }

    fn unknown(self) -> WakeResult {
        if self == Self::Inspect {
            WakeResult::Unavailable
        } else {
            WakeResult::Uncertain
        }
    }

    fn decode(self, bytes: &[u8], purpose: &str) -> Option<WakeResult> {
        let report: Report = serde_json::from_slice(bytes).ok()?;
        if report.version != 1 || report.purpose != purpose {
            return None;
        }
        use WakeResult::{Empty, Issued, Present, Refused, Unavailable, Uncertain};
        match (self, report.outcome) {
            (Self::Inspect, result @ (Empty | Present | Unavailable))
            | (Self::Stage | Self::Enter, result @ (Issued | Refused | Uncertain)) => Some(result),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_reply_for_the_same_step_is_evidence() {
        let reply = br#"{"version":1,"purpose":"reverie-boxed-wake-v1","outcome":"refused"}"#;
        let purpose = "reverie-boxed-wake-v1";
        assert_eq!(
            WakeStep::Enter.decode(reply, purpose),
            Some(WakeResult::Refused)
        );
        assert_eq!(WakeStep::Inspect.decode(reply, purpose), None);
        assert_eq!(WakeStep::Stage.decode(b"refused", purpose), None);
        assert_eq!(WakeStep::Stage.unknown(), WakeResult::Uncertain);
    }
}
