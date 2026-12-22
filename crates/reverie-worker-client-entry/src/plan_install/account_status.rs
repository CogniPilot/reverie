//! Observe the selected provider with a private copy of its sealed sign-in.
mod process;

use super::{Failure, Result, files::Files, generation, input, join, need};
use nix::{
    fcntl::{OFlag, openat},
    sys::stat::Mode,
    unistd::{geteuid, mkdtemp},
};
use reverie_contracts::plan_install_receipt::{
    Provider,
    account_status::{Probe, ROLE, Status},
};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const HOME: &str = "/home/agent";

fn parse(raw: &[OsString]) -> Result<Probe> {
    let text = raw
        .iter()
        .map(|value| {
            value
                .to_str()
                .ok_or_else(|| Failure::refused("account-arguments"))
        })
        .collect::<Result<Vec<_>>>()?;
    match text.as_slice() {
        [
            "worker-client",
            ROLE,
            "--expected-digest",
            manifest,
            "--operation",
            operation,
            "--projection-digest",
            projection,
            "--provider",
            provider,
        ] => Probe::parse(manifest, operation, projection, provider)
            .ok_or_else(|| Failure::refused("account-arguments")),
        _ => Err(Failure::refused("account-arguments")),
    }
}

pub(crate) fn arguments(raw: &[OsString]) -> Option<Result<Probe>> {
    (raw.first().is_some_and(|value| value == "worker-client")
        && raw.get(1).is_some_and(|value| value == ROLE))
    .then(|| parse(raw))
}

pub(crate) fn run(probe: Probe) -> Result<()> {
    crate::install::qualify(probe.manifest())?;
    let mut files = Files::new();
    let result = (|| {
        let (directory, auth_digest) =
            generation::account_directory(&mut files, Path::new(HOME), &probe)?;
        observe(
            &mut files,
            directory,
            probe.provider(),
            &auth_digest,
            Path::new("/tmp"),
            process::confirm,
        )
    })();
    join(result, files.close_all())?;
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &Status::authenticated(probe.provider()))
        .map_err(|error| Failure::new("account-receipt", error))?;
    writeln!(output)
        .and_then(|()| output.flush())
        .map_err(|error| Failure::new("account-write", error))
}

fn observe(
    files: &mut Files,
    directory: usize,
    provider: Provider,
    auth_digest: &str,
    temporary: &Path,
    confirm: impl FnOnce(Provider, &Path) -> Result<()>,
) -> Result<()> {
    let credential = provider.credential();
    let bytes = Zeroizing::new(files.read(directory, credential, input::AUTH_LIMIT, true)?);
    need(
        !bytes.is_empty() && input::digest(&bytes) == auth_digest,
        "account-material-changed",
    )?;
    let scratch = Scratch::create(temporary)?;
    let result = (|| {
        scratch.copy(credential, &bytes)?;
        drop(bytes);
        files.current()?;
        confirm(provider, &scratch.path)?;
        files.current()
    })();
    join(result, scratch.cleanup())
}

struct Scratch {
    path: PathBuf,
    files: Files,
    id: usize,
}

impl Scratch {
    fn create(parent: &Path) -> Result<Self> {
        let path = mkdtemp(&parent.join("reverie-account-probe-XXXXXX"))
            .map_err(|error| Failure::new("account-scratch", error))?;
        let mut files = Files::new();
        let id = files.root(&path, geteuid().as_raw(), true)?;
        Ok(Self { path, files, id })
    }

    fn copy(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let mut file = File::from(
            openat(
                self.files.file(self.id)?,
                name,
                OFlag::O_WRONLY
                    | OFlag::O_CREAT
                    | OFlag::O_EXCL
                    | OFlag::O_NOFOLLOW
                    | OFlag::O_CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map_err(|error| Failure::new("account-copy", error))?,
        );
        file.write_all(bytes)
            .map_err(|error| Failure::new("account-copy", error))?;
        self.files.current()
    }

    fn cleanup(mut self) -> Result<()> {
        let result = self.files.current().and_then(|()| {
            fs::remove_dir_all(&self.path).map_err(|error| Failure::new("account-cleanup", error))
        });
        join(result, self.files.close_all())
    }
}

#[cfg(test)]
mod tests;
