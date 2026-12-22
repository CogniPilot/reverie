//! Bounded Office-side sign-in verification for a single selected account.
use crate::command_capture::{Capture, Output};
use reverie_contracts::{
    plan_install_receipt::{
        Provider,
        account_status::cli::{self, LoginState},
        placement::routes_account,
    },
    plan_move_status::AccountSelection,
};
use reverie_store::plan_account::Snapshot;
use std::{ffi::OsStr, io, path::Path, time::Duration};
use tokio::process::Command;

const TIMEOUT: Duration = Duration::from_secs(10);
const OUTPUT_LIMIT: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    NotSignedIn,
    Changed,
    Unavailable,
}

impl Failure {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotSignedIn => "PLAN_DESTINATION_NOT_SIGNED_IN",
            Self::Changed => "PLAN_DESTINATION_CHANGED",
            Self::Unavailable => "PLAN_DESTINATION_UNAVAILABLE",
        }
    }
}

pub async fn read_profile(
    provider: Provider,
    directory: &Path,
    binary: Option<&Path>,
) -> LoginState {
    let capture = match start(provider, directory, binary, false) {
        Ok(capture) => capture,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return LoginState::Unavailable,
        Err(_) => return LoginState::Error,
    };
    match capture.output().await {
        Ok(output) => login_state(provider, &output),
        Err(_) => LoginState::Error,
    }
}

pub struct Pending {
    snapshot: Snapshot,
    provider: Provider,
    capture: Capture,
}

pub struct Confirmed {
    snapshot: Snapshot,
    provider: Provider,
}

/// Private evidence of the exact login observed by the provider process.
/// The actor still owns authorization to append or execute a move.
pub struct Verified {
    selection: AccountSelection,
    provider: Provider,
    digest: String,
}

impl Pending {
    /// The installed caller resolves the account and authorizes the probe before dispatch.
    pub fn start(selection: AccountSelection, binary: Option<&Path>) -> Result<Self, Failure> {
        let provider = Provider::from(selection.provider());
        let directory = selection.real_dir().to_owned();
        let mut snapshot = Snapshot::capture(selection).map_err(|error| {
            if error.has_unconfirmed_close() {
                Failure::Changed
            } else {
                Failure::NotSignedIn
            }
        })?;
        match start(provider, &directory, binary, true) {
            Ok(capture) => Ok(Self {
                snapshot,
                provider,
                capture,
            }),
            Err(_) => Err(deny(&mut snapshot, Failure::Unavailable)),
        }
    }

    pub async fn finish(self) -> Result<Confirmed, Failure> {
        let Self {
            mut snapshot,
            provider,
            capture,
        } = self;
        let Ok(output) = capture.output().await else {
            return Err(deny(&mut snapshot, Failure::Unavailable));
        };
        if snapshot.require().is_err() {
            return Err(deny(&mut snapshot, Failure::Changed));
        }
        match login_state(provider, &output) {
            LoginState::SignedIn
                if cli::authenticated(provider, &output.bytes, &output.diagnostic) =>
            {
                Ok(Confirmed { snapshot, provider })
            }
            LoginState::SignedIn | LoginState::SignedOut => {
                Err(deny(&mut snapshot, Failure::NotSignedIn))
            }
            LoginState::Unavailable | LoginState::Error => {
                Err(deny(&mut snapshot, Failure::Unavailable))
            }
        }
    }
}

impl Confirmed {
    /// Consume the observation only after independently resolving the current
    /// catalogue entry. The returned harness contains no credential material.
    pub fn seal(mut self, selection: Option<AccountSelection>) -> Result<Verified, Failure> {
        let verified = selection
            .filter(|selection| self.snapshot.matches_selection(selection))
            .and_then(|selection| {
                let digest = self
                    .snapshot
                    .descriptor()
                    .ok()?
                    .snapshot_digest()
                    .to_owned();
                Some(Verified {
                    selection,
                    provider: self.provider,
                    digest,
                })
            });
        self.snapshot.close().map_err(|_| Failure::Changed)?;
        verified.ok_or(Failure::Changed)
    }
}

impl Verified {
    pub fn mode(&self) -> &'static str {
        self.provider.directory()
    }

    pub fn require_selection(&self, selection: Option<&AccountSelection>) -> Result<(), Failure> {
        selection
            .filter(|selection| selection.digest() == self.selection.digest())
            .map(|_| ())
            .ok_or(Failure::Changed)
    }

    /// Recheck the exact selection and login after other potentially slow probes.
    pub fn require_current(&self, selection: Option<&AccountSelection>) -> Result<(), Failure> {
        self.require_selection(selection)?;
        self.require_login()
    }

    /// Check the seed and independent live custody immediately before publication.
    pub fn require_reservation(
        &self,
        account: &str,
        provider: &str,
        digest: &str,
    ) -> Result<(), Failure> {
        if account != self.selection.id()
            || provider != self.provider.as_str()
            || digest != self.digest
        {
            return Err(Failure::Changed);
        }
        self.require_login()
    }

    fn require_login(&self) -> Result<(), Failure> {
        let mut observed =
            Snapshot::capture(self.selection.clone()).map_err(|_| Failure::Changed)?;
        let same = observed
            .descriptor()
            .is_ok_and(|row| row.snapshot_digest() == self.digest);
        observed.close().map_err(|_| Failure::Changed)?;
        same.then_some(()).ok_or(Failure::Changed)
    }
}

fn deny(snapshot: &mut Snapshot, failure: Failure) -> Failure {
    if snapshot.close().is_ok() {
        failure
    } else {
        Failure::Changed
    }
}

fn start(
    provider: Provider,
    directory: &Path,
    binary: Option<&Path>,
    selected: bool,
) -> io::Result<Capture> {
    if !directory.is_absolute() || binary.is_some_and(|path| !path.is_absolute()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let command = login_command(provider, directory, binary, selected);
    Capture::start(command, None, TIMEOUT, [OUTPUT_LIMIT; 2])
}

fn login_command(
    provider: Provider,
    directory: &Path,
    binary: Option<&Path>,
    selected: bool,
) -> Command {
    let name = binary.map_or_else(|| OsStr::new(provider.directory()), Path::as_os_str);
    let mut command = Command::new(name);
    if selected {
        for (key, _) in std::env::vars_os() {
            if key.to_str().is_some_and(routes_account) {
                command.env_remove(key);
            }
        }
        command.current_dir("/").env("REVERIE_INSTALL_CLIS", "none");
    }
    command
        .env(provider.config_variable(), directory)
        .args(cli::arguments(provider));
    command
}

fn login_state(provider: Provider, output: &Output) -> LoginState {
    cli::classify(
        provider,
        output.status.success(),
        &output.bytes,
        &output.diagnostic,
    )
}

#[cfg(test)]
mod tests;
