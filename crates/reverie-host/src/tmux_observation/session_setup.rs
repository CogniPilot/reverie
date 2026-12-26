//! Create the Office pane and apply the tmux history policy on the same socket.
use super::{DEADLINE, DIAGNOSTIC_BYTES, PANE_IDENTITY, run_command};
use crate::command_capture::Capture;
use crate::tmux_client::{command, issue, socket_command};
use crate::tmux_launch::RespawnPane;
use reverie_core::terminal_reconcile::local_name_fragment;
use std::{collections::HashMap, num::NonZeroU64};
use tokio::{sync::OnceCell, task::JoinSet};

const START_DIRECTORY: &str = "/tmp";
const HISTORY_UPDATES_IN_FLIGHT: usize = 8;

#[derive(Default)]
pub struct TmuxSessionSetup {
    live_history: OnceCell<bool>,
}

impl TmuxSessionSetup {
    pub async fn set_history(&self, socket: &str, sessions: Vec<String>, limit: NonZeroU64) {
        if !self.live_history(socket).await {
            apply_history(socket, None, limit).await;
            return;
        }
        let mut pending = JoinSet::new();
        for name in sessions
            .into_iter()
            .filter(|name| local_name_fragment(name).is_some())
        {
            let socket = socket.to_owned();
            pending.spawn(async move { apply_history(&socket, Some(&name), limit).await });
            if pending.len() >= HISTORY_UPDATES_IN_FLIGHT {
                let _ = pending.join_next().await;
            }
        }
        while pending.join_next().await.is_some() {}
    }

    /// Resolve the host history policy before taking the application's dispatch lock.
    pub async fn prepare(
        &self,
        socket: &str,
        name: String,
        limit: NonZeroU64,
        environment: HashMap<String, String>,
    ) -> Option<NewSession> {
        local_name_fragment(&name)?;
        let mut client = socket_command(socket)?;
        let live = self.live_history(socket).await;
        client
            .current_dir(START_DIRECTORY)
            .env_clear()
            .envs(environment)
            .env_remove("TMUX")
            .args(session_args(
                &name,
                limit,
                live,
                START_DIRECTORY,
                &[],
                Some(PANE_IDENTITY),
            ));
        Some(NewSession { client, name })
    }

    pub(super) async fn live_history(&self, socket: &str) -> bool {
        *self
            .live_history
            .get_or_init(|| query_live_history(socket))
            .await
    }
}

pub struct NewSession {
    client: tokio::process::Command,
    name: String,
}

impl NewSession {
    /// The identity comes from `new-session` itself, in its own tmux command queue.
    pub fn start(self) -> Option<CreatedSession> {
        let capture = Capture::start(self.client, None, DEADLINE, [DIAGNOSTIC_BYTES; 2]).ok()?;
        Some(CreatedSession {
            capture,
            name: self.name,
        })
    }
}

pub struct CreatedSession {
    capture: Capture,
    name: String,
}

impl CreatedSession {
    pub async fn pane(self) -> Option<RespawnPane> {
        let output = self.capture.output().await.ok()?;
        if !output.status.success() {
            return None;
        }
        RespawnPane::from_stamp(&self.name, output.bytes.strip_suffix(b"\n")?)
    }
}

async fn query_live_history(socket: &str) -> bool {
    let Some(mut client) = command(socket) else {
        return false;
    };
    client.arg("-V");
    let Ok(output) = run_command(client, DIAGNOSTIC_BYTES, DIAGNOSTIC_BYTES).await else {
        return false;
    };
    output.status.success() && live_history_version(&String::from_utf8_lossy(&output.bytes))
}

fn live_history_version(version: &str) -> bool {
    let Some((major, suffix)) = version
        .trim_start_matches(|ch: char| !ch.is_ascii_digit())
        .split_once('.')
    else {
        return false;
    };
    let minor = suffix
        .split(|ch: char| !ch.is_ascii_digit())
        .next()
        .unwrap_or_default();
    matches!((major.parse::<u32>(), minor.parse::<u32>()), (Ok(major), Ok(minor)) if (major, minor) >= (3, 7))
}

pub(super) fn session_args(
    name: &str,
    limit: NonZeroU64,
    live_history: bool,
    directory: &str,
    tail: &[String],
    identity: Option<&str>,
) -> Vec<String> {
    let mut args = Vec::new();
    if !live_history {
        // tmux < 3.7 samples the global history limit when allocating a pane.
        args.extend(history_args(None, limit));
        args.push(";".into());
    }
    let target = format!("={name}:");
    args.extend(
        [
            "new-session",
            "-d",
            "-s",
            name,
            "-c",
            directory,
            "-x",
            "120",
            "-y",
            "40",
        ]
        .map(str::to_owned),
    );
    if let Some(format) = identity {
        args.extend(["-P", "-F", format].map(str::to_owned));
    }
    args.extend(tail.iter().cloned());
    args.push(";".into());
    args.extend(history_args(Some(name), limit));
    args.extend([";", "set-option", "-t", &target, "remain-on-exit", "on"].map(str::to_owned));
    args
}

fn history_args(name: Option<&str>, limit: NonZeroU64) -> Vec<String> {
    let mut args = vec!["set-option".to_owned()];
    match name {
        Some(name) => args.extend(["-t".into(), format!("={name}:")]),
        None => args.push("-g".into()),
    }
    args.extend(["history-limit".into(), limit.to_string()]);
    args
}

async fn apply_history(socket: &str, name: Option<&str>, limit: NonZeroU64) {
    let Some(mut client) = command(socket) else {
        return;
    };
    client.args(history_args(name, limit));
    if let Some(effect) = issue(client, None, false) {
        let _ = effect.confirmed().await;
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::tmux_observation::{available, tests::Fixture};
    use std::process::Stdio;

    const SESSION: &str = "reverie-abcd";

    #[test]
    fn tmux_versions_select_preserving_or_live_history_changes() {
        assert!(!live_history_version("tmux 3.6a\n"));
        assert!(!live_history_version("tmux unknown\n"));
        assert!(live_history_version("tmux 3.7b\n"));
        assert!(live_history_version("tmux next-4.0\n"));
    }

    #[test]
    fn only_older_versions_write_the_global_limit_before_creation() {
        let limit = NonZeroU64::new(2000).unwrap();
        let args = |live| {
            session_args(
                SESSION,
                limit,
                live,
                START_DIRECTORY,
                &[],
                Some(PANE_IDENTITY),
            )
        };
        let live = args(true);
        let legacy = args(false);
        assert!(!live.contains(&"-g".to_owned()));
        assert_eq!(
            legacy[..5],
            ["set-option", "-g", "history-limit", "2000", ";"]
        );
        assert_eq!(legacy[5..], live);
    }

    #[tokio::test]
    async fn prepares_a_cold_session_and_preserves_the_older_pane_limit() {
        if !available().await {
            return;
        }
        let fixture = Fixture::new();
        let setup = TmuxSessionSetup::default();
        let initial = NonZeroU64::new(2727).unwrap();
        let mut environment: HashMap<_, _> = std::env::vars().collect();
        environment.insert(
            "HOME".into(),
            std::env::temp_dir().to_string_lossy().into_owned(),
        );
        environment.insert("SHELL".into(), "/bin/sh".into());
        assert!(
            setup
                .prepare(&fixture.0, SESSION.into(), initial, environment)
                .await
                .unwrap()
                .start()
                .unwrap()
                .pane()
                .await
                .is_some()
        );
        assert_eq!(
            read(
                &fixture,
                &[
                    "display-message",
                    "-pt",
                    "=reverie-abcd:",
                    "#{pane_width}|#{pane_height}|#{history_limit}"
                ]
            ),
            "120|40|2727"
        );
        assert_eq!(
            read(
                &fixture,
                &[
                    "show-options",
                    "-v",
                    "-t",
                    "=reverie-abcd:",
                    "remain-on-exit"
                ]
            ),
            "on"
        );
        setup
            .set_history(
                &fixture.0,
                vec![SESSION.into()],
                NonZeroU64::new(4000).unwrap(),
            )
            .await;
        let expected = if setup.live_history(&fixture.0).await {
            "4000"
        } else {
            "2727"
        };
        assert_eq!(
            read(
                &fixture,
                &[
                    "display-message",
                    "-pt",
                    "=reverie-abcd:",
                    "#{history_limit}"
                ]
            ),
            expected
        );
    }

    fn read(fixture: &Fixture, args: &[&str]) -> String {
        let output = fixture
            .command()
            .args(args)
            .stdout(Stdio::piped())
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }
}
