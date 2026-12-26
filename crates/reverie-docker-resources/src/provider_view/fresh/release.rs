//! Restore the adopted pane's inherited settings after an exact recovery.
use super::{Fresh, START_MARKER, strings};
use crate::provider_view::{
    Pane, REFUSED, Result, Scope, pane_pid, positive_decimal,
    recovery::{KEEP_HOOK, MARKER, tmux_stdout},
    wake::{all, reference},
};
use reverie_contracts::{boxed_provider::RecoveryRelease, tmux_source};
use reverie_core::ids::NativeOperationId;

const RECEIPT: &str = "@reverie-provider-recovery-release";
const APPLIED: &str = "reverie-recovery-settings-restored";
const TARGET: [&str; 6] = [
    "pid",
    "session_id",
    "window_id",
    "pane_id",
    "pane_pid",
    "pane_dead",
];

pub(in crate::provider_view) fn check_unarmed(
    scope: &Scope,
    pane: &str,
    session: &str,
) -> Result<()> {
    Settings::read(scope, pane, session)?.check_unarmed()?;
    let markers = scope.read_target(&format!("#{{{MARKER}}}|#{{{START_MARKER}}}"))?;
    if markers != "|\n" {
        return Err(REFUSED);
    }
    Ok(())
}

pub(super) fn run(
    scope: &Scope,
    fresh: &Fresh<'_>,
    adopted: &str,
    change: bool,
) -> Result<RecoveryRelease> {
    let live = fresh.replacement(scope)?;
    let identity = format!("{}:{}", live.selection.pid, live.start);
    if adopted != identity {
        return Err(REFUSED);
    }
    let receipt = format!("{}:{identity}", fresh.marker());
    if change {
        let before = Snapshot::read(scope, &live)?;
        if !before.settings.clean(&receipt) {
            before.settings.check_owned(fresh, &receipt)?;
            fresh.prove_provider(scope, &live)?;
            before.apply(scope, &receipt)?;
        }
    }
    let cleaned = Snapshot::read(scope, &live)?;
    fresh.prove_provider(scope, &live)?;
    if !cleaned.settings.clean(&receipt) || Snapshot::read(scope, &live)? != cleaned {
        return Err(REFUSED);
    }
    Ok(RecoveryRelease::Cleaned)
}

#[derive(Debug, Eq, PartialEq)]
struct Snapshot {
    target: [String; TARGET.len()],
    settings: Settings,
}

impl Snapshot {
    fn read(scope: &Scope, live: &Pane) -> Result<Self> {
        let format = TARGET.map(|field| format!("#{{{field}}}")).join("|");
        let values = scope.read_target(&format)?;
        let target: [String; TARGET.len()] = values
            .strip_suffix('\n')
            .ok_or(REFUSED)?
            .split('|')
            .map(str::to_owned)
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| REFUSED)?;
        let [server, session, window, pane, pid, dead] = &target;
        positive_decimal(server)?;
        if !reference(session, '$')
            || !reference(window, '@')
            || pane != &live.selection.pane
            || pid != &live.selection.pid.to_string()
            || dead != "0"
        {
            return Err(REFUSED);
        }
        let settings = Settings::read(scope, pane, session)?;
        Ok(Self { target, settings })
    }

    fn apply(&self, scope: &Scope, receipt: &str) -> Result<()> {
        let output = tmux_stdout(
            scope,
            &[
                "if-shell",
                "-F",
                "-t",
                &self.target[3],
                &self.condition(),
                &self.commands(receipt)?,
            ],
        )?;
        if output.strip_suffix('\n') != Some(APPLIED) {
            return Err(REFUSED);
        }
        Ok(())
    }

    fn condition(&self) -> String {
        let mut checks = TARGET
            .iter()
            .zip(&self.target)
            .map(|(field, value)| comparison(field, value))
            .collect::<Vec<_>>();
        checks.push(comparison(
            RECEIPT,
            self.settings.receipt.as_deref().unwrap_or_default(),
        ));
        for (field, value) in self.settings.options() {
            if let Some(value) = value {
                checks.push(comparison(field, value));
            }
        }
        if !self.settings.hook.is_empty() {
            checks.push(comparison("pane-died", KEEP_HOOK));
        }
        all(&checks)
    }

    fn commands(&self, receipt: &str) -> Result<String> {
        let [_, session, _, pane, ..] = &self.target;
        let mut commands = Vec::new();
        let current = self.settings.receipt.as_deref();
        if current != Some(receipt) {
            let flags = if current.is_none() { "-po" } else { "-p" };
            commands.push(strings(["set-option", flags, "-t", pane, RECEIPT, receipt]));
        }
        if !self.settings.hook.is_empty() {
            commands.push(strings(["set-hook", "-u", "-t", session, "pane-died"]));
        }
        for (option, value) in self.settings.options() {
            if value.is_some() {
                commands.push(strings(["set-option", "-pu", "-t", pane, option]));
            }
        }
        commands.push(strings(["display-message", "-p", APPLIED]));
        let wire = tmux_source::encode(&commands).map_err(|_| REFUSED)?;
        Ok(wire.lines().collect::<Vec<_>>().join(" ; "))
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Settings {
    stop: Option<String>,
    start: Option<String>,
    remain: Option<String>,
    receipt: Option<String>,
    hook: String,
}

impl Settings {
    fn read(scope: &Scope, pane: &str, session: &str) -> Result<Self> {
        Ok(Self {
            stop: local_value(scope, pane, MARKER)?,
            start: local_value(scope, pane, START_MARKER)?,
            remain: local_value(scope, pane, "remain-on-exit")?,
            receipt: local_value(scope, pane, RECEIPT)?,
            hook: tmux_stdout(scope, &["show-hooks", "-t", session, "pane-died"])?,
        })
    }

    fn check_unarmed(&self) -> Result<()> {
        if self.has_temporary_settings() {
            return Err(REFUSED);
        }
        if let Some(receipt) = &self.receipt {
            check_receipt(receipt)?;
        }
        Ok(())
    }

    fn options(&self) -> [(&'static str, Option<&str>); 3] {
        [
            ("remain-on-exit", self.remain.as_deref()),
            (START_MARKER, self.start.as_deref()),
            (MARKER, self.stop.as_deref()),
        ]
    }

    fn check_owned(&self, fresh: &Fresh<'_>, receipt: &str) -> Result<()> {
        let retry = self.receipt.as_deref() == Some(receipt);
        if let Some(found) = &self.receipt {
            check_receipt(found)?;
        }
        if let Some(stop) = &self.stop {
            fresh.retention().marker_provider(stop)?;
        } else if !retry {
            return Err(REFUSED);
        }
        if !owned(self.start.as_deref(), &fresh.marker(), retry)
            || !owned(self.remain.as_deref(), "on", retry)
            || !owned(
                (!self.hook.is_empty()).then_some(self.hook.as_str()),
                &format!("pane-died[0] {KEEP_HOOK}\n"),
                retry,
            )
        {
            return Err(REFUSED);
        }
        Ok(())
    }

    fn clean(&self, receipt: &str) -> bool {
        self.receipt.as_deref() == Some(receipt) && !self.has_temporary_settings()
    }

    fn has_temporary_settings(&self) -> bool {
        !self.hook.is_empty() || self.options().iter().any(|(_, value)| value.is_some())
    }
}

fn owned(value: Option<&str>, expected: &str, retry: bool) -> bool {
    value == Some(expected) || (retry && value.is_none())
}

fn check_receipt(receipt: &str) -> Result<()> {
    let mut parts = receipt.split(':');
    for _ in 0..2 {
        NativeOperationId::parse(parts.next().ok_or(REFUSED)?).map_err(|_| REFUSED)?;
    }
    pane_pid(parts.next().ok_or(REFUSED)?)?;
    positive_decimal(parts.next().ok_or(REFUSED)?)?;
    if parts.next().is_some() {
        return Err(REFUSED);
    }
    Ok(())
}

fn local_value(scope: &Scope, pane: &str, option: &str) -> Result<Option<String>> {
    let raw = tmux_stdout(scope, &["show-options", "-pqv", "-t", pane, option])?;
    if raw.is_empty() {
        return Ok(None);
    }
    Ok(Some(raw.strip_suffix('\n').ok_or(REFUSED)?.to_owned()))
}

fn comparison(field: &str, value: &str) -> String {
    format!("#{{==:#{{{field}}},{value}}}")
}

#[cfg(test)]
mod tests;
