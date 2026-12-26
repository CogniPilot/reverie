//! Start an admitted local tmux pane effect with an opaque provider program.
use crate::{
    command_capture::Capture,
    tmux_client::{DEADLINE, IssuedCommand, command, guarded_args, issue, quoted},
    tmux_observation::{
        ExpectedPane, PANE_IDENTITY, environment_arguments, matches_pane_state, read_identity,
    },
};
use reverie_core::terminal_reconcile::local_name_fragment;
use std::collections::HashMap;

pub struct PaneLaunch {
    pub program: String,
    pub only_if_dead: bool,
    pub boxed: bool,
    pub environment: HashMap<String, String>,
}

/// The active pane selected for an in-place restart, including a tmux identity
/// check that still works when its original process has exited.
#[derive(PartialEq, Eq)]
pub struct RespawnPane {
    name: String,
    pid: i32,
    stamp: String,
}

impl RespawnPane {
    pub async fn observe(socket: &str, name: &str, pid: i32, dead_only: bool) -> Option<Self> {
        local_name_fragment(name)?;
        let stamp = read_identity(socket, &format!("={name}:")).await?;
        let expected = ExpectedPane { name, pid };
        let matched = matches_pane_state(&expected, &stamp, "1")
            || !dead_only && matches_pane_state(&expected, &stamp, "0");
        if !matched || pid <= 1 {
            return None;
        }
        Some(Self {
            name: name.to_owned(),
            pid,
            stamp: String::from_utf8(stamp).ok()?,
        })
    }

    /// Accept a live pane identity returned by the command which actually created it.
    pub(crate) fn from_stamp(name: &str, stamp: &[u8]) -> Option<Self> {
        let pid = std::str::from_utf8(stamp)
            .ok()?
            .split(' ')
            .nth(4)?
            .parse()
            .ok()?;
        if pid <= 1 || !matches_pane_state(&ExpectedPane { name, pid }, stamp, "0") {
            return None;
        }
        Some(Self {
            name: name.to_owned(),
            pid,
            stamp: String::from_utf8(stamp.to_vec()).ok()?,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Change the session environment only while it still selects this observed pane.
    pub fn start_environment(
        &self,
        socket: &str,
        key: &str,
        value: Option<&str>,
    ) -> Option<IssuedCommand> {
        let args = environment_arguments(&self.name, key, value)?;
        let action = quoted(&args) + " ; display-message -p pane-applied";
        let (client, script) = self.guard(socket, &action)?;
        issue(client, Some(script), true)
    }

    /// Discard only this unlaunched placeholder.
    pub fn start_discard(self, socket: &str) -> Option<IssuedCommand> {
        let target = format!("={}", self.name);
        let action =
            quoted(&["kill-session", "-t", &target]) + " ; display-message -p pane-applied";
        let (client, script) = self.guard(socket, &action)?;
        issue(client, Some(script), true)
    }

    fn guard(&self, socket: &str, action: &str) -> Option<(tokio::process::Command, String)> {
        let target = self.target();
        let check = format!("#{{==:{PANE_IDENTITY},{}}}", self.stamp);
        let script = quoted(&guarded_args(&target, &check, action)) + "\n";
        let mut client = command(socket)?;
        client.args(["source-file", "-"]);
        Some((client, script))
    }

    /// Confirm a different process in the same tmux server, session, window and pane.
    pub async fn replacement_pid(&self, socket: &str) -> Option<i32> {
        let stamp = read_identity(socket, &self.target()).await?;
        let mut fields = std::str::from_utf8(&stamp).ok()?.split(' ');
        if !fields.by_ref().take(4).eq(self.stamp.split(' ').take(4)) {
            return None;
        }
        let pid = fields.next()?.parse().ok()?;
        (pid > 1 && pid != self.pid && fields.nth(1)? == self.name).then_some(pid)
    }

    fn target(&self) -> String {
        format!("={}:", self.name)
    }
}

/// One provider launch whose tmux queue reports the replacement's actual identity.
pub struct PaneCreation {
    capture: Capture,
    original: RespawnPane,
}

impl PaneCreation {
    pub fn start(socket: &str, pane: RespawnPane, launch: PaneLaunch) -> Option<Self> {
        let target = pane.target();
        let args = arguments(&target, launch.program, false, launch.boxed)?;
        let report = quoted(&["display-message", "-p", "-t", &target, PANE_IDENTITY]);
        let action = format!("{} ; {report}", quoted(&args));
        let (mut client, script) = pane.guard(socket, &action)?;
        client.env_clear().envs(launch.environment);
        let capture = Capture::start(client, Some(script), DEADLINE, [512; 2]).ok()?;
        Some(Self {
            capture,
            original: pane,
        })
    }

    pub async fn pid(self, socket: &str) -> Option<i32> {
        let receipt = self.capture.output().await.ok()?;
        if !receipt.status.success() {
            return None;
        }
        let stamp = std::str::from_utf8(receipt.bytes.strip_suffix(b"\n")?).ok()?;
        let mut fields = stamp.split(' ');
        if !fields
            .by_ref()
            .take(4)
            .eq(self.original.stamp.split(' ').take(4))
        {
            return None;
        }
        let pid: i32 = fields.next()?.parse().ok()?;
        if pid <= 1
            || pid == self.original.pid
            || self.original.replacement_pid(socket).await != Some(pid)
        {
            return None;
        }
        Some(pid)
    }
}

/// Start only if tmux still selects the observed pane at the effect boundary.
pub fn start_respawn(
    socket: &str,
    pane: &RespawnPane,
    launch: PaneLaunch,
) -> Option<IssuedCommand> {
    let target = pane.target();
    let args = arguments(&target, launch.program, launch.only_if_dead, launch.boxed)?;
    let action = quoted(&args) + " ; display-message -p pane-applied";
    let (mut client, script) = pane.guard(socket, &action)?;
    client.env_clear().envs(launch.environment);
    issue(client, Some(script), true)
}

fn arguments(
    target: &str,
    program: String,
    only_if_dead: bool,
    boxed: bool,
) -> Option<Vec<String>> {
    if program.contains('\0') {
        return None;
    }
    let mut args = vec!["respawn-pane".to_owned()];
    if !only_if_dead {
        args.push("-k".into());
    }
    // The pane program changes into the workspace after starting. Mounts in
    // transition can make a workspace unsuitable as the tmux launch directory.
    args.extend(
        [
            "-c",
            "/tmp",
            "-t",
            target,
            if boxed { "/bin/bash" } else { "bash" },
            "-c",
        ]
        .map(str::to_owned),
    );
    args.push(program);
    Some(args)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::tmux_observation::{available, tests::Fixture};
    use std::time::Duration;
    use std::{fs, path::Path};

    const NAME: &str = "reverie-abcd";
    const OUTPUT: &str = "literal $PATH `tick` $(sub) ; 語";

    #[tokio::test]
    async fn a_captured_respawn_cannot_replace_a_newer_process_in_the_same_pane() {
        use crate::{tmux_client::EffectOutcome, tmux_observation::active_pane_pid};

        if !available().await {
            return;
        }
        let fixture = Fixture::new();
        assert!(
            fixture
                .command()
                .args(["new-session", "-d", "-s", NAME, "exec sleep 30"])
                .status()
                .unwrap()
                .success()
        );
        let first_pid = active_pane_pid(&fixture.0, NAME).await.unwrap();
        let observed = RespawnPane::observe(&fixture.0, NAME, first_pid, false)
            .await
            .unwrap();
        assert!(
            start_respawn(&fixture.0, &observed, launch("exec sleep 30", false, false))
                .unwrap()
                .confirmed()
                .await
        );
        let current_pid = active_pane_pid(&fixture.0, NAME).await.unwrap();
        assert_ne!(first_pid, current_pid);
        let refused =
            start_respawn(&fixture.0, &observed, launch("exit 62", false, false)).unwrap();
        assert_eq!(refused.outcome().await, EffectOutcome::Refused);
        assert_eq!(active_pane_pid(&fixture.0, NAME).await, Some(current_pid));
    }

    #[tokio::test]
    async fn launch_keeps_the_provider_program_opaque_and_respects_dead_only() {
        if !available().await {
            return;
        }
        for boxed in [false, true]
            .into_iter()
            .filter(|boxed| !boxed || Path::new("/bin/bash").is_file())
        {
            let fixture = Fixture::new();
            assert!(
                fixture
                    .command()
                    .args(["new-session", "-d", "-s", NAME, "cat"])
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(
                fixture
                    .command()
                    .args(["set-option", "-t", NAME, "remain-on-exit", "on"])
                    .status()
                    .unwrap()
                    .success()
            );
            let output = std::env::temp_dir().join(format!("{}.output", fixture.0));
            let quoted_path = output.to_str().unwrap().replace('\'', "'\\''");
            let program = format!("printf '%s\\n' '{OUTPUT}' > '{quoted_path}';");
            let pid = crate::tmux_observation::active_pane_pid(&fixture.0, NAME)
                .await
                .unwrap();
            assert!(
                RespawnPane::observe(&fixture.0, NAME, pid, true)
                    .await
                    .is_none()
            );
            assert!(!output.exists());
            let pane = RespawnPane::observe(&fixture.0, NAME, pid, false)
                .await
                .unwrap();
            assert!(
                start_respawn(&fixture.0, &pane, launch(&program, false, boxed))
                    .unwrap()
                    .confirmed()
                    .await
            );
            wait_for_output(&output).await;
        }
    }

    fn launch(program: &str, only_if_dead: bool, boxed: bool) -> PaneLaunch {
        PaneLaunch {
            program: program.into(),
            only_if_dead,
            boxed,
            environment: std::env::vars().collect(),
        }
    }

    async fn wait_for_output(path: &Path) {
        let expected = format!("{OUTPUT}\n");
        let result =
            tokio::time::timeout(Duration::from_secs(3), await_content(path, &expected)).await;
        let observed = fs::read_to_string(path);
        let _ = fs::remove_file(path);
        assert!(
            result.is_ok(),
            "Expected pane output, observed {observed:?}"
        );
    }

    async fn await_content(path: &Path, expected: &str) {
        while fs::read_to_string(path).as_deref().ok() != Some(expected) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
