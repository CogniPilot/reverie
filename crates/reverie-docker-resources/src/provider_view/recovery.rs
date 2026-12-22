//! Keep the original boxed pane attached while retiring its exact Claude process.

use super::{
    Hook, Input, Mode, Pane, REFUSED, Result, Scope, custody,
    fresh::{START_MARKER, release},
    pane_pid, positive_decimal,
    processes::{
        ClaudeProcesses, ProcessIdentity, TerminalIdentity, original_exited, terminal_is_clear,
    },
    wake::{CaptureGuard, Frame, all},
};
use reverie_contracts::boxed_provider::{DecisionSelection, RecoveryReady, RecoveryStop};
use reverie_core::ids::NativeOperationId;
use rustix::{
    fd::OwnedFd,
    io::Errno,
    process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal},
};
use std::io;

pub(super) const MARKER: &str = "@reverie-provider-recovery";
pub(super) const KEEP_HOOK: &str = "display-message -p reverie-recovery-retained";
const ARMED: &str = "reverie-recovery-armed";

pub(super) fn ready(scope: &Scope, pane: &Pane) -> Result<String> {
    if scope.hooks != Hook::Generation {
        return Err(REFUSED);
    }
    custody::validate_running_helper()?;
    custody::validate_claude_launcher()?;
    let (frame, processes) = Frame::read_claude_decision(scope, pane)?;
    let selection = frame.claude_decision()?.ok_or(REFUSED)?;
    let _pinned = OriginalClaude::pin(processes)?;
    release::check_unarmed(scope, &pane.selection.pane, frame.guard.session_reference())?;
    let (current, selected) = decision(scope, pane, selection)?;
    if current.guard != frame.guard || selected != processes {
        return Err(REFUSED);
    }
    RecoveryReady::new(selection).encode().map_err(|_| REFUSED)
}

pub(super) fn run(scope: &Scope, input: &Input, pane: &Pane) -> Result<String> {
    if scope.hooks != Hook::Generation {
        return Err(REFUSED);
    }
    custody::validate_running_helper()?;
    let attempt = NativeOperationId::parse(input.recovery_attempt.as_deref().ok_or(REFUSED)?)
        .map_err(|_| REFUSED)?;
    let retention = Retention::new(&attempt, pane);
    let outcome = match (input.mode, input.recovery_selection.as_deref()) {
        (Mode::RecoveryStop, Some(selection)) => stop(
            scope,
            &retention,
            DecisionSelection::from_argument(selection).ok_or(REFUSED)?,
        )?,
        (Mode::RecoveryStopped, None) => retention.stopped(scope)?,
        _ => return Err(REFUSED),
    };
    outcome.encode().map_err(|_| REFUSED)
}

fn stop(
    scope: &Scope,
    retention: &Retention<'_>,
    selection: DecisionSelection,
) -> Result<RecoveryStop> {
    let pane = retention.pane;
    let (before, original) = decision(scope, pane, selection)?;
    let pinned = OriginalClaude::pin(original)?;
    let marker = retention.marker(original);
    retention.arm(scope, &before.guard, &marker)?;
    if !retention.retained(scope, &before.guard, &marker)? {
        return Err(REFUSED);
    }
    let (after, current) = decision(scope, pane, selection)?;
    if before.guard != after.guard || original != current {
        return Err(REFUSED);
    }
    pinned.terminate()?;
    Ok(RecoveryStop::SignalAccepted)
}

fn decision(
    scope: &Scope,
    pane: &Pane,
    selection: DecisionSelection,
) -> Result<(Frame, ClaudeProcesses)> {
    let (frame, original) = Frame::read_claude_decision(scope, pane)?;
    if frame.claude_decision()? != Some(selection) {
        return Err(REFUSED);
    }
    Ok((frame, original))
}

struct OriginalClaude {
    launcher: Option<OwnedFd>,
    provider: OwnedFd,
}

impl OriginalClaude {
    fn pin(original: ClaudeProcesses) -> Result<Self> {
        Ok(Self {
            launcher: original.launcher.map(pin_process).transpose()?,
            provider: pin_process(original.provider)?,
        })
    }

    fn terminate(self) -> Result<()> {
        // Retire the exact stock launcher first so an unsuccessful Claude exit
        // cannot start another resume candidate in this pane.
        if let Some(launcher) = self.launcher {
            terminate(&launcher, Signal::KILL)?;
        }
        terminate(&self.provider, Signal::TERM)
    }
}

fn pin_process(original: ProcessIdentity) -> Result<OwnedFd> {
    let pid = Pid::from_raw(original.pid).ok_or(REFUSED)?;
    pidfd_open(pid, PidfdFlags::empty()).map_err(|error| io::Error::from(error).into())
}

fn terminate(process: &OwnedFd, signal: Signal) -> Result<()> {
    match pidfd_send_signal(process, signal) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(error) => Err(io::Error::from(error).into()),
    }
}

pub(super) struct Retention<'a> {
    pane: &'a Pane,
    prefix: String,
}

impl<'a> Retention<'a> {
    pub(super) fn new(attempt: &NativeOperationId, pane: &'a Pane) -> Self {
        Self {
            pane,
            prefix: format!(
                "{}:{}:{}:",
                attempt.as_str(),
                pane.selection.pid,
                pane.start
            ),
        }
    }

    fn marker(&self, original: ClaudeProcesses) -> String {
        format!(
            "{}{}:{}:{}:{}",
            self.prefix,
            original.provider.pid,
            original.provider.birth,
            original.terminal.session,
            original.terminal.tty
        )
    }

    pub(super) fn marker_provider(
        &self,
        marker: &str,
    ) -> Result<(ProcessIdentity, TerminalIdentity)> {
        let mut fields = marker.strip_prefix(&self.prefix).ok_or(REFUSED)?.split(':');
        let provider = ProcessIdentity {
            pid: pane_pid(fields.next().ok_or(REFUSED)?)?,
            birth: positive_decimal(fields.next().ok_or(REFUSED)?)?,
        };
        let session = pane_pid(fields.next().ok_or(REFUSED)?)?;
        let device = fields.next().ok_or(REFUSED)?;
        let tty: i32 = device.parse().map_err(|_| REFUSED)?;
        if provider.pid == self.pane.selection.pid && provider.birth != self.pane.start {
            return Err(REFUSED);
        }
        if tty == 0 || tty.to_string() != device || fields.next().is_some() {
            return Err(REFUSED);
        }
        Ok((provider, TerminalIdentity { session, tty }))
    }

    fn arm(&self, scope: &Scope, guard: &CaptureGuard, marker: &str) -> Result<()> {
        let pane = &self.pane.selection.pane;
        let session = guard.session_reference();
        release::check_unarmed(scope, pane, session)?;
        let condition = all(&[
            guard.condition(),
            format!("#{{==:#{{{MARKER}}},}}"),
            format!("#{{==:#{{{START_MARKER}}},}}"),
        ]);
        let action = retention_commands(session, pane, marker);
        let output = tmux_stdout(scope, &["if-shell", "-F", "-t", pane, &condition, &action])?;
        if output.strip_suffix('\n') != Some(ARMED) {
            return Err(REFUSED);
        }
        Ok(())
    }

    fn retained(&self, scope: &Scope, guard: &CaptureGuard, marker: &str) -> Result<bool> {
        let hooks = tmux_stdout(
            scope,
            &["show-hooks", "-t", guard.session_reference(), "pane-died"],
        )?;
        Ok(hooks == format!("pane-died[0] {KEEP_HOOK}\n")
            && scope.read_target(&format!("#{{{MARKER}}}|#{{remain-on-exit}}"))?
                == format!("{marker}|on\n"))
    }

    pub(super) fn stopped(&self, scope: &Scope) -> Result<RecoveryStop> {
        if custody::checked_socket(&scope.socket)?.is_none() {
            return Err(REFUSED);
        }
        let (provider, terminal) = self.stopped_provider(scope)?;
        if !original_exited(self.pane.selection.pid, self.pane.start)?
            || !original_exited(provider.pid, provider.birth)?
            || !terminal_is_clear(terminal)?
            || self.stopped_provider(scope)? != (provider, terminal)
        {
            return Err(REFUSED);
        }
        Ok(RecoveryStop::Stopped)
    }

    fn stopped_provider(&self, scope: &Scope) -> Result<(ProcessIdentity, TerminalIdentity)> {
        scope.verify_binding()?;
        if scope.provider_generation()? != self.pane.selection.hooks {
            return Err(REFUSED);
        }
        let format =
            format!("#{{pane_dead}}|#{{pane_id}}|#{{pane_pid}}|#{{{MARKER}}}|#{{remain-on-exit}}");
        let pane = &self.pane.selection;
        let observed = scope.read_target(&format)?;
        let marker = observed
            .strip_prefix(&format!("1|{}|{}|", pane.pane, pane.pid))
            .and_then(|value| value.strip_suffix("|on\n"))
            .ok_or(REFUSED)?;
        self.marker_provider(marker)
    }
}

fn retention_commands(session: &str, pane: &str, marker: &str) -> String {
    format!(
        "set-option -po -t {pane} {MARKER} {marker} ; set-option -po -t {pane} remain-on-exit on ; \
         set-hook -a -t '{session}' pane-died '{KEEP_HOOK}' ; display-message -p {ARMED}"
    )
}

pub(super) fn tmux_stdout(scope: &Scope, args: &[&str]) -> Result<String> {
    let output = scope.query(args, 4096)?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(REFUSED);
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests;
