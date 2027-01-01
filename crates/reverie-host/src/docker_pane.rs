//! Retire only a pane installed by the registered container launch. A
//! notification to the console is not an instruction to run an Engine command.
use crate::{
    office_docker_command::PackagedDockerCommand, office_docker_transport::PACKAGED_ENGINE_SOCKET,
};
use reverie_contracts::boxed_provider::{ENVIRONMENT, Namespace, TMUX};
use reverie_core::{
    docker_pane::DockerPane,
    ids::{ContainerId, ProfileSessionId},
};
use std::{process::Stdio, time::Duration};
use tokio::{process::Command, runtime::Handle, time::timeout};

const END_MS: u32 = 5_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Engine {
    Docker,
    Podman,
}

#[derive(Debug, Eq, PartialEq)]
pub struct InnerEnd {
    engine: Engine,
    local: bool,
    arguments: Vec<String>,
}

pub struct Placement<'a> {
    pub container: &'a str,
    pub engine: Engine,
    pub context: Option<&'a str>,
    pub daemon_host: Option<&'a str>,
    pub employee: Option<Namespace>,
}

fn is_name(text: &str) -> bool {
    (1..=255).contains(&text.len())
        && text.as_bytes()[0].is_ascii_alphanumeric()
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

impl Placement<'_> {
    fn endpoint(&self) -> Option<Vec<String>> {
        let mut flags = Vec::new();
        if let Some(context) = self.context {
            if !is_name(context) {
                return None;
            }
            flags.extend(["--context".to_string(), context.to_string()]);
        }
        if let Some(host) = self.daemon_host {
            if host.is_empty()
                || host.len() > 4096
                || host.starts_with('-')
                || host.chars().any(char::is_control)
            {
                return None;
            }
            flags.extend(["-H".to_string(), host.to_string()]);
        }
        Some(flags)
    }

    pub fn registered_end(&self, session: &str, key: &str) -> Option<InnerEnd> {
        let pane = DockerPane::checked(session, self.employee.is_some(), key)?;
        if !is_name(self.container) {
            return None;
        }
        let mut arguments = self.endpoint()?;
        let local = self.engine == Engine::Docker
            && self.context.is_none()
            && self.daemon_host == Some(format!("unix://{PACKAGED_ENGINE_SOCKET}").as_str());
        if local {
            arguments.clear();
        }
        arguments.push("exec".into());
        if let Some(namespace) = self.employee {
            if !local || ContainerId::parse(self.container).is_err() {
                return None;
            }
            let id = ProfileSessionId::parse(session).ok()?;
            arguments.extend(
                ENVIRONMENT
                    .iter()
                    .flat_map(|value| ["--env".to_owned(), (*value).to_owned()]),
            );
            arguments.extend([
                self.container.into(),
                TMUX.into(),
                "-u".into(),
                "-L".into(),
                namespace.socket_label(&id),
            ]);
        } else {
            arguments.extend([
                self.container.into(),
                "tmux".into(),
                "-L".into(),
                "reverie-docker".into(),
            ]);
        }
        arguments.extend(pane.stop());
        Some(InnerEnd {
            engine: self.engine,
            local,
            arguments,
        })
    }
}

impl InnerEnd {
    /// As in the legacy manager this cleanup is best effort. Dispatch once
    /// in the publication scope, without a shell or an asynchronous retry.
    pub fn issue(self) {
        let Ok(runtime) = Handle::try_current() else {
            return;
        };
        if self.local {
            self.issue_packaged(&runtime);
            return;
        }
        let engine = match self.engine {
            Engine::Docker => "docker",
            Engine::Podman => "podman",
        };
        let launched = Command::new(engine)
            .args(self.arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn();
        if let Ok(child) = launched {
            runtime.spawn(reap(child));
        }
    }

    fn issue_packaged(self, runtime: &Handle) {
        if let Ok(command) = PackagedDockerCommand::start(self.arguments, None, END_MS) {
            runtime.spawn(async move {
                let _ = command.finish().await;
            });
        }
    }
}

async fn reap(mut child: tokio::process::Child) {
    if timeout(Duration::from_millis(u64::from(END_MS)), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
    }
}

#[cfg(test)]
mod tests;
