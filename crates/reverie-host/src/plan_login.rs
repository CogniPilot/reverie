//! Run the Office account's stock OAuth client in a dedicated tmux session.
//! The installed caller selects the account and owns request authorization.
mod pane;

use crate::command_capture;
use pane::Pane;
use reverie_contracts::plan_install_receipt::{
    Provider,
    account_login::{Screen, Status, authorization_code, parse_screen},
    account_status::cli,
    placement::routes_account,
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tokio::{process::Command, sync::Mutex as AsyncMutex, task::spawn_blocking};

const LIMIT: usize = 128 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    ProviderUnavailable,
    AccountBusy,
    PaneUnavailable,
    InvalidCode,
    Completed,
}

pub struct Tools {
    claude: PathBuf,
    codex: PathBuf,
    path: OsString,
    active: Arc<Mutex<HashSet<PathBuf>>>,
}

impl Tools {
    pub fn new(path: OsString, claude: PathBuf, codex: PathBuf) -> Self {
        Self {
            claude,
            codex,
            path,
            active: Arc::default(),
        }
    }

    fn binary(&self, provider: Provider) -> &Path {
        match provider {
            Provider::Anthropic => &self.claude,
            Provider::Openai => &self.codex,
        }
    }

    pub async fn check(&self, provider: Provider) -> Result<(), Failure> {
        let mut command = Command::new(self.binary(provider));
        provider_environment(&mut command, &self.path);
        command.arg("--version");
        let output = command_capture::read(command, TIMEOUT, LIMIT, LIMIT)
            .await
            .map_err(|_| Failure::ProviderUnavailable)?;
        output
            .status
            .success()
            .then_some(())
            .ok_or(Failure::ProviderUnavailable)
    }

    pub async fn signed_in(&self, provider: Provider, directory: &Path) -> bool {
        credential_time(directory, provider).await.is_some()
            && read_status(provider, directory, self.binary(provider), &self.path)
                .await
                .logged_in
    }

    pub async fn open(&self, provider: Provider, directory: &Path) -> Result<Session, Failure> {
        let directory = account_directory(directory).await?;
        let id = pane::login_id()?;
        let credential = directory.join(provider.credential());
        if !self
            .active
            .lock()
            .map_err(|_| Failure::Unavailable)?
            .insert(credential.clone())
        {
            return Err(Failure::AccountBusy);
        }
        let previous = credential_time(&directory, provider).await;
        let pane = Pane::start(&id, &self.path, self.binary(provider), provider, &directory).await;
        let pane = match pane {
            Ok(pane) => pane,
            Err((error, closed)) => {
                if closed {
                    release(&self.active, &credential)?;
                }
                return Err(error);
            }
        };
        Ok(Session {
            provider,
            directory,
            credential,
            previous,
            pane,
            id,
            binary: self.binary(provider).to_owned(),
            path: self.path.clone(),
            active: self.active.clone(),
            closed: AsyncMutex::default(),
        })
    }
}

pub struct Session {
    provider: Provider,
    directory: PathBuf,
    credential: PathBuf,
    previous: Option<SystemTime>,
    pane: Pane,
    id: String,
    binary: PathBuf,
    path: OsString,
    active: Arc<Mutex<HashSet<PathBuf>>>,
    closed: AsyncMutex<bool>,
}

pub struct Observation {
    pub screen: Screen,
    pub credentials_changed: bool,
}

impl Session {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub async fn observe(&self) -> Result<Observation, Failure> {
        let closed = self.closed.lock().await;
        if *closed {
            return Err(Failure::Completed);
        }
        let (text, exit_code) = self.pane.observe().await?;
        let current = credential_time(&self.directory, self.provider).await;
        Ok(Observation {
            screen: parse_screen(self.provider, &text, exit_code),
            credentials_changed: current.is_some() && current != self.previous,
        })
    }

    pub async fn submit(&self, input: &str) -> Result<(), Failure> {
        if self.provider != Provider::Anthropic {
            return Err(Failure::InvalidCode);
        }
        let code = authorization_code(input).ok_or(Failure::InvalidCode)?;
        let closed = self.closed.lock().await;
        if *closed {
            return Err(Failure::Completed);
        }
        self.pane.submit(code).await
    }

    pub async fn status(&self) -> Status {
        read_status(self.provider, &self.directory, &self.binary, &self.path).await
    }

    pub async fn close(&self) -> Result<(), Failure> {
        let mut closed = self.closed.lock().await;
        if !*closed {
            self.pane.close().await?;
            release(&self.active, &self.credential)?;
            *closed = true;
        }
        Ok(())
    }
}

async fn read_status(provider: Provider, directory: &Path, binary: &Path, path: &OsStr) -> Status {
    let mut command = Command::new(binary);
    provider_environment(&mut command, path);
    command
        .env(provider.config_variable(), directory)
        .args(cli::arguments(provider));
    let output = command_capture::read(command, Duration::from_secs(20), LIMIT, LIMIT).await;
    output.map_or(
        Status {
            logged_in: false,
            who: None,
        },
        |output| {
            let logged_in = output.status.success()
                && cli::authenticated(provider, &output.bytes, &output.diagnostic);
            let who = if logged_in && provider == Provider::Anthropic {
                serde_json::from_slice::<ClaudeIdentity>(&output.bytes)
                    .ok()
                    .and_then(|identity| identity.email)
            } else {
                None
            };
            Status { logged_in, who }
        },
    )
}

#[derive(Deserialize)]
struct ClaudeIdentity {
    email: Option<String>,
}

async fn account_directory(path: &Path) -> Result<PathBuf, Failure> {
    if !path.is_absolute() {
        return Err(Failure::Unavailable);
    }
    let path = path.to_owned();
    spawn_blocking(move || {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(&path)?;
        fs::canonicalize(path)
    })
    .await
    .map_err(|_| Failure::Unavailable)?
    .map_err(|_| Failure::Unavailable)
}

async fn credential_time(directory: &Path, provider: Provider) -> Option<SystemTime> {
    let path = directory.join(provider.credential());
    spawn_blocking(move || fs::metadata(path).ok()?.modified().ok())
        .await
        .ok()
        .flatten()
}

fn release(active: &Mutex<HashSet<PathBuf>>, credential: &Path) -> Result<(), Failure> {
    active
        .lock()
        .map_err(|_| Failure::Unavailable)?
        .remove(credential);
    Ok(())
}

fn provider_environment(command: &mut Command, path: &OsStr) {
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_some_and(routes_account) {
            command.env_remove(key);
        }
    }
    command
        .env("PATH", path)
        .env("BROWSER", "true")
        .env("REVERIE_INSTALL_CLIS", "none")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("TMUX");
}
