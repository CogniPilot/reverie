//! Fixed boxed provider command data shared by the office and worker capsule.
use super::{DecisionSelection, HookMode, Hooks, InvalidObservation, Pane};
use crate::cli_launch::FreshClaudeLaunch;
use reverie_core::ids::{ContainerId, NativeOperationId, ProfileSessionId};

pub const PROGRAM: &str = "/opt/reverie-worker-tools/reverie-docker-resources";
pub const TMUX: &str = "/opt/reverie-worker-tools/bin/tmux";
pub const PROBE_LABEL: &str = "org.reverie.worker-provider-probe";
pub const ENVIRONMENT: &[&str] = &[
    "TMUX=",
    "TMUX_TMPDIR=/tmp",
    "TERMINFO=/opt/reverie-worker-tools/share/terminfo",
    "TERMINFO_DIRS=/opt/reverie-worker-tools/share/terminfo",
    "LOCALE_ARCHIVE=/opt/reverie-worker-tools/share/locale/locale-archive",
    "GCONV_PATH=",
    "LOCPATH=",
    "GLIBC_TUNABLES=",
    "OPENSSL_CONF=",
    "OPENSSL_MODULES=",
    "OPENSSL_ENGINES=",
    "LD_ORIGIN_PATH=",
    "NODE_OPTIONS=",
    "NODE_PATH=",
    "LD_PRELOAD=",
    "LD_AUDIT=",
    "LD_LIBRARY_PATH=",
];

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Namespace {
    Shared,
    Session,
}

impl Namespace {
    pub fn parse(value: Option<&str>) -> Result<Self, InvalidObservation> {
        match value {
            None => Ok(Self::Shared),
            Some("session-v1") => Ok(Self::Session),
            _ => Err(InvalidObservation),
        }
    }

    pub fn argument(self) -> Option<&'static str> {
        match self {
            Self::Shared => None,
            Self::Session => Some("--runtime-namespace=session-v1"),
        }
    }

    pub fn socket_label(self, session: &ProfileSessionId) -> String {
        match self {
            Self::Shared => "reverie-docker".to_owned(),
            Self::Session => format!("reverie-docker-{session}"),
        }
    }
}

#[derive(Clone, Copy)]
pub enum ProbeMode {
    Presence,
    Observe,
    Work,
    Attach,
}

impl ProbeMode {
    pub fn parse(value: &str) -> Result<Self, InvalidObservation> {
        match value {
            "presence" => Ok(Self::Presence),
            "observe" => Ok(Self::Observe),
            "work" => Ok(Self::Work),
            "attach" => Ok(Self::Attach),
            _ => Err(InvalidObservation),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Presence => "presence",
            Self::Observe => "observe",
            Self::Work => "work",
            Self::Attach => "attach",
        }
    }
}

pub struct Probe {
    pub session: ProfileSessionId,
    pub operation: NativeOperationId,
    pub hooks: HookMode,
    pub namespace: Namespace,
}

impl Probe {
    pub fn arguments(&self, mode: ProbeMode) -> Vec<&str> {
        self.action_arguments(mode.as_str())
    }

    fn action_arguments<'a>(&'a self, action: &'a str) -> Vec<&'a str> {
        let mut args = vec![PROGRAM, "provider-view"];
        args.extend(self.namespace.argument());
        args.extend([
            action,
            self.session.as_str(),
            self.operation.as_str(),
            self.hooks.as_str(),
        ]);
        args
    }

    /// The host's read-only query always observes an existing pane.
    pub fn observe_arguments<'a>(&'a self, container: &'a ContainerId) -> Vec<&'a str> {
        let mut args = docker_exec(container);
        args.extend(self.arguments(ProbeMode::Observe));
        args
    }

    pub fn plan_activity_arguments(&self, container: &ContainerId, pane: &Pane) -> Vec<String> {
        self.pane_arguments(container, pane, "plan-activity")
    }

    pub fn decision_arguments(&self, container: &ContainerId, pane: &Pane) -> Option<Vec<String>> {
        self.claude_arguments(container, pane, "decision")
    }

    /// This read also proves that the installed helper supports guarded recovery.
    pub fn recovery_decision_arguments(
        &self,
        container: &ContainerId,
        pane: &Pane,
    ) -> Option<Vec<String>> {
        self.claude_arguments(container, pane, "recovery-decision")
    }

    fn claude_arguments(
        &self,
        container: &ContainerId,
        pane: &Pane,
        mode: &str,
    ) -> Option<Vec<String>> {
        if self.hooks != HookMode::Generation || !matches!(pane.hooks, Hooks::Generation(_)) {
            return None;
        }
        Some(self.pane_arguments(container, pane, mode))
    }

    /// Fixed recovery operations on the original Claude pane. None is read-only stopped evidence.
    pub fn recovery_stop_arguments(
        &self,
        container: &ContainerId,
        pane: &Pane,
        attempt: &NativeOperationId,
        selection: Option<DecisionSelection>,
    ) -> Option<Vec<String>> {
        let mode = if selection.is_some() {
            "recovery-stop"
        } else {
            "recovery-stopped"
        };
        let mut args = self.claude_arguments(container, pane, mode)?;
        args.extend(["--recovery-attempt".to_owned(), attempt.as_str().to_owned()]);
        if let Some(selection) = selection {
            args.extend([
                "--recovery-selection".to_owned(),
                selection.argument().to_owned(),
            ]);
        }
        Some(args)
    }

    /// Only a validated stock argv can reach the worker's fresh-start mode.
    pub fn recovery_start_arguments(
        &self,
        container: &ContainerId,
        pane: &Pane,
        attempt: &NativeOperationId,
        generation: &NativeOperationId,
        launch: Option<&FreshClaudeLaunch>,
    ) -> Option<Vec<String>> {
        let mode = if launch.is_some() {
            "recovery-start"
        } else {
            "recovery-started"
        };
        let mut args =
            self.recovery_generation_arguments(container, pane, mode, attempt, generation)?;
        if let Some(launch) = launch {
            args.extend(["--recovery-launch".to_owned(), launch.encode().ok()?]);
        }
        Some(args)
    }

    /// Release only the exact adopted provider. The observation mode leaves the pane untouched.
    pub fn recovery_release_arguments(
        &self,
        container: &ContainerId,
        original: &Pane,
        adopted: &Pane,
        attempt: &NativeOperationId,
        change: bool,
    ) -> Option<Vec<String>> {
        let Hooks::Generation(hook) = &adopted.hooks else {
            return None;
        };
        let generation = NativeOperationId::parse(hook.as_str()).ok()?;
        if adopted.id != original.id
            || (adopted.pid == original.pid && adopted.start_ticks == original.start_ticks)
            || adopted.hooks == original.hooks
        {
            return None;
        }
        let mode = if change {
            "recovery-release"
        } else {
            "recovery-released"
        };
        let mut args =
            self.recovery_generation_arguments(container, original, mode, attempt, &generation)?;
        args.extend([
            "--recovery-adopted".to_owned(),
            format!("{}:{}", adopted.pid, adopted.start_ticks),
        ]);
        Some(args)
    }

    fn recovery_generation_arguments(
        &self,
        container: &ContainerId,
        pane: &Pane,
        mode: &str,
        attempt: &NativeOperationId,
        generation: &NativeOperationId,
    ) -> Option<Vec<String>> {
        let mut args = self.claude_arguments(container, pane, mode)?;
        args.extend([
            "--recovery-attempt".to_owned(),
            attempt.as_str().to_owned(),
            "--recovery-generation".to_owned(),
            generation.as_str().to_owned(),
        ]);
        Some(args)
    }

    fn pane_arguments(&self, container: &ContainerId, pane: &Pane, mode: &str) -> Vec<String> {
        let mut args = docker_exec(container);
        args.extend(self.action_arguments(mode));
        let generation = match &pane.hooks {
            Hooks::None => "",
            Hooks::Generation(generation) => generation.as_str(),
        };
        let mut args: Vec<String> = args.into_iter().map(str::to_owned).collect();
        args.extend([
            pane.id.clone(),
            pane.pid.to_string(),
            pane.start_ticks.clone(),
            generation.to_owned(),
        ]);
        args
    }
}

fn docker_exec(container: &ContainerId) -> Vec<&str> {
    let mut args = vec!["exec"];
    args.extend(ENVIRONMENT.iter().flat_map(|value| ["--env", value]));
    args.push(container.as_str());
    args
}
