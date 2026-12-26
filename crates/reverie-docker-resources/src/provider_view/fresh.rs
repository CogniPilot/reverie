//! Guard the retained pane's one fresh Claude start and observe its result.

use super::{
    Hook, Input, Mode, Pane, REFUSED, Result, Scope, custody, positive_decimal, processes,
    recovery::{MARKER, Retention, tmux_stdout},
    wake::{all, reference},
};
use reverie_contracts::{
    boxed_provider::RecoveryStart, cli_launch::FreshClaudeLaunch, tmux_source,
};
use reverie_core::{ids::NativeOperationId, provider_hooks::Generation};

pub(super) mod release;

pub(super) const START_MARKER: &str = "@reverie-provider-recovery-start";
const ISSUED: &str = "reverie-fresh-start-issued";
const FIELDS: [&str; 9] = [
    "pid",
    "session_id",
    "window_id",
    "pane_id",
    "pane_pid",
    "pane_dead",
    MARKER,
    "remain-on-exit",
    START_MARKER,
];

pub(super) fn run(scope: &Scope, input: &Input, pane: &Pane) -> Result<String> {
    if scope.hooks != Hook::Generation || input.recovery_selection.is_some() {
        return Err(REFUSED);
    }
    custody::validate_running_helper()?;
    let attempt = native_id(input.recovery_attempt.as_deref())?;
    let generation = native_id(input.recovery_generation.as_deref())?;
    if attempt == generation
        || attempt.as_str() == scope.session.as_str()
        || attempt == scope.operation
        || generation.as_str() == scope.session.as_str()
        || generation == scope.operation
        || pane
            .selection
            .hooks
            .as_ref()
            .is_none_or(|hook| hook.matches(generation.as_str()))
    {
        return Err(REFUSED);
    }
    let fresh = Fresh {
        pane,
        attempt,
        generation,
    };
    let report = match (
        input.mode,
        input.recovery_launch.as_deref(),
        input.recovery_adopted.as_deref(),
    ) {
        (Mode::RecoveryStart, Some(wire), None) => fresh.start(scope, wire)?.encode(),
        (Mode::RecoveryStarted, None, None) => fresh.observe(scope)?.encode(),
        (Mode::RecoveryRelease | Mode::RecoveryReleased, None, Some(adopted)) => {
            release::run(scope, &fresh, adopted, input.mode == Mode::RecoveryRelease)?.encode()
        }
        _ => return Err(REFUSED),
    };
    report.map_err(|_| REFUSED)
}

fn native_id(raw: Option<&str>) -> Result<NativeOperationId> {
    NativeOperationId::parse(raw.ok_or(REFUSED)?).map_err(|_| REFUSED)
}

struct Fresh<'a> {
    pane: &'a Pane,
    attempt: NativeOperationId,
    generation: NativeOperationId,
}

impl Fresh<'_> {
    fn marker(&self) -> String {
        format!("{}:{}", self.attempt.as_str(), self.generation.as_str())
    }

    fn start(&self, scope: &Scope, wire: &str) -> Result<RecoveryStart> {
        let launch = FreshClaudeLaunch::decode(wire, &self.attempt).map_err(|_| REFUSED)?;
        custody::validate_claude_launcher()?;
        let retention = self.retention();
        retention.stopped(scope)?;
        let values = read_values(scope)?;
        let guard = StartGuard::new(values, self.pane, &retention)?;
        let action = start_commands(&guard, &self.marker(), &self.generation, launch)?;
        let output = tmux_stdout(
            scope,
            &[
                "if-shell",
                "-F",
                "-t",
                &self.pane.selection.pane,
                &guard.condition(),
                &action,
            ],
        )?;
        if output.strip_suffix('\n') != Some(ISSUED) {
            return Err(REFUSED);
        }
        Ok(RecoveryStart::SpawnIssued)
    }

    fn observe(&self, scope: &Scope) -> Result<RecoveryStart> {
        let live = self.replacement(scope)?;
        let before = read_values(scope)?;
        self.prove_markers(&before, &live)?;
        self.prove_provider(scope, &live)?;
        if read_values(scope)? != before {
            return Err(REFUSED);
        }
        Ok(RecoveryStart::FreshProvider)
    }

    fn replacement(&self, scope: &Scope) -> Result<Pane> {
        let live = scope.live_pane()?;
        let generation = Generation::parse(self.generation.as_str().to_owned()).ok_or(REFUSED)?;
        if live.selection.pane != self.pane.selection.pane
            || (live.selection.pid == self.pane.selection.pid && live.start == self.pane.start)
            || live.selection.hooks.as_ref() != Some(&generation)
        {
            return Err(REFUSED);
        }
        Ok(live)
    }

    fn prove_provider(&self, scope: &Scope, live: &Pane) -> Result<()> {
        let selected = processes::foreground_claude(live.selection.pid, live.start)?;
        if selected.launcher.is_some()
            || !processes::has_fresh_conversation(selected.provider, self.attempt.as_str())?
            || scope.live_pane()? != *live
        {
            return Err(REFUSED);
        }
        Ok(())
    }

    fn prove_markers(&self, values: &[String; FIELDS.len()], live: &Pane) -> Result<()> {
        if values[3] != live.selection.pane
            || values[4] != live.selection.pid.to_string()
            || values[5] != "0"
            || values[7] != "on"
            || values[8] != self.marker()
        {
            return Err(REFUSED);
        }
        self.retention().marker_provider(&values[6])?;
        Ok(())
    }

    fn retention(&self) -> Retention<'_> {
        Retention::new(&self.attempt, self.pane)
    }
}

fn read_values(scope: &Scope) -> Result<[String; FIELDS.len()]> {
    let format = FIELDS
        .iter()
        .map(|field| format!("#{{{field}}}"))
        .collect::<Vec<_>>()
        .join("|");
    let raw = scope.read_target(&format)?;
    raw.strip_suffix('\n')
        .ok_or(REFUSED)?
        .split('|')
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| REFUSED)
}

struct StartGuard([String; FIELDS.len()]);

impl StartGuard {
    fn new(values: [String; FIELDS.len()], pane: &Pane, retention: &Retention<'_>) -> Result<Self> {
        let [
            server,
            session,
            window,
            id,
            pid,
            dead,
            stop,
            remain,
            started,
        ] = &values;
        positive_decimal(server)?;
        if !reference(session, '$')
            || !reference(window, '@')
            || id != &pane.selection.pane
            || pid != &pane.selection.pid.to_string()
            || dead != "1"
            || remain != "on"
            || !started.is_empty()
        {
            return Err(REFUSED);
        }
        retention.marker_provider(stop)?;
        Ok(Self(values))
    }

    fn condition(&self) -> String {
        let comparisons = FIELDS
            .iter()
            .zip(&self.0)
            .map(|(field, value)| format!("#{{==:#{{{field}}},{value}}}"))
            .collect::<Vec<_>>();
        all(&comparisons)
    }
}

fn start_commands(
    guard: &StartGuard,
    marker: &str,
    generation: &NativeOperationId,
    launch: FreshClaudeLaunch,
) -> Result<String> {
    let session = guard.0[1].as_str();
    let pane = guard.0[3].as_str();
    let mut spawn = vec![
        "respawn-pane".to_owned(),
        "-t".to_owned(),
        pane.to_owned(),
        "-e".to_owned(),
        format!("REVERIE_HOOK_GENERATION={}", generation.as_str()),
    ];
    spawn.extend(launch.installed_arguments());
    let batch = [
        strings(["set-option", "-po", "-t", pane, START_MARKER, marker]),
        strings([
            "set-environment",
            "-t",
            session,
            "REVERIE_HOOK_GENERATION",
            generation.as_str(),
        ]),
        spawn,
        strings(["display-message", "-p", ISSUED]),
    ];
    let encoded = tmux_source::encode(&batch).map_err(|_| REFUSED)?;
    Ok(encoded.lines().collect::<Vec<_>>().join(" ; "))
}

fn strings<const N: usize>(words: [&str; N]) -> Vec<String> {
    words.into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests;
