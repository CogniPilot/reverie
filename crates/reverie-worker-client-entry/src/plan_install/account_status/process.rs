//! Bound both output streams and settle the private CLI before releasing its files.
use super::{Result, need};
use crate::bounded_process::{self, Output};
use reverie_contracts::plan_install_receipt::{Provider, account_status::cli};
use std::{ffi::OsStr, path::Path, time::Duration};
use tokio::process::Command;

const CAP: usize = 65_536;
const DEADLINE: Duration = Duration::from_secs(8);

pub(super) fn confirm(provider: Provider, scratch: &Path) -> Result<()> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into());
    let stdout = bounded_process::run(command(provider, scratch, &path), DEADLINE, CAP)?;
    need(is_authenticated(provider, &stdout), "account-status")
}

fn command(provider: Provider, scratch: &Path, path: &OsStr) -> Command {
    let mut command = Command::new(provider.directory());
    command
        .env_clear()
        .env("PATH", path)
        .env("HOME", super::HOME)
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env(provider.config_variable(), scratch)
        .current_dir(scratch)
        .args(cli::arguments(provider));
    command
}

fn is_authenticated(provider: Provider, output: &Output) -> bool {
    cli::authenticated(provider, &output.stdout, &output.stderr)
}

#[cfg(test)]
mod tests;
