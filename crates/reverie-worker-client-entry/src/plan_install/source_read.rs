//! Fixed read-only observer for the temporary plan-move container.
mod args;
mod history;
#[cfg(test)]
mod tests;
use super::{
    Failure, Result,
    files::Files,
    generation::{self, SourceGeneration, encode},
    input::{AUTH_LIMIT, Context, Provider, digest},
    need,
};
use args::{Generation, Read, Request};
use serde::Serialize;
use std::{
    ffi::OsString,
    fs::File,
    io::{Read as _, Write},
    path::Path,
};
use zeroize::{Zeroize, Zeroizing};

pub(crate) struct Arguments(Request);

pub(crate) fn arguments(raw: &[OsString]) -> Option<Result<Arguments>> {
    args::request(raw).map(|result| result.map(Arguments))
}

pub(crate) fn run(arguments: Arguments) -> Result<()> {
    process_guard()?;
    let capsule = crate::client_qualification::installed(&arguments.0.capsule)?;
    let receipt = observe(
        &arguments.0,
        Path::new("/home/agent"),
        Path::new("/source-account"),
    )?;
    capsule
        .require_installed()
        .map_err(|error| Failure::new("capsule-current", error))?;
    let bytes = Zeroizing::new(encode(&receipt)?);
    let mut output = std::io::stdout().lock();
    output
        .write_all(&bytes)
        .and_then(|()| output.write_all(b"\n"))
        .and_then(|()| output.flush())
        .map_err(|error| Failure::new("receipt-write", error))
}

fn process_guard() -> Result<()> {
    let uid = nix::unistd::geteuid();
    need(!uid.is_root() && uid == nix::unistd::getuid(), "process")?;
    let proc = nix::sys::statfs::statfs("/proc").map_err(|error| Failure::new("process", error))?;
    need(
        proc.filesystem_type() == nix::sys::statfs::PROC_SUPER_MAGIC,
        "process",
    )?;
    let mut status = Vec::new();
    File::open("/proc/self/status")
        .and_then(|file| file.take(65537).read_to_end(&mut status))
        .map_err(|error| Failure::new("process", error))?;
    reverie_contracts::resource_actor::require_peer_kernel_status(&status)
        .map_err(|_| Failure::refused("process"))
}

fn observe(request: &Request, home: &Path, account: &Path) -> Result<Receipt> {
    let mut files = Files::reader();
    let result = (|| {
        let root = generation::open_home(&mut files, home, request.home)?;
        let receipt = match &request.read {
            Read::Home => {
                let identity = files.identity(root)?;
                Receipt::Home(HomeReceipt {
                    version: 1,
                    purpose: "reverie-plan-source-home-v1",
                    home_dev: identity.dev.to_string(),
                    home_ino: identity.ino.to_string(),
                    uid: identity.uid,
                    gid: identity.gid,
                })
            }
            Read::Context {
                thread,
                provider,
                source,
            } => Receipt::Context(ContextReceipt {
                version: 1,
                purpose: "reverie-plan-source-context-v1",
                provider: *provider,
                context: history::context(&mut files, root, account, *provider, source, thread)?,
            }),
            Read::Auth {
                provider,
                generation,
            } => Receipt::Auth(auth(&mut files, root, *provider, generation)?),
        };
        files.current()?;
        Ok(receipt)
    })();
    crate::install::join(result, files.close_all())
}

fn selected_generation(
    files: &mut Files,
    home: usize,
    provider: Provider,
    requested: &Generation,
) -> Result<SourceGeneration> {
    let generation =
        generation::retained_source(files, home, &requested.operation, &requested.projection)?;
    let config = files.identity(generation.config)?;
    need(
        generation.material.provider == provider
            && generation.material.account_id == requested.account
            && config.dev == requested.identity.dev
            && config.ino == requested.identity.ino
            && digest(&encode(&generation.readback)?) == requested.context_digest,
        "generation",
    )?;
    Ok(generation)
}

fn auth(
    files: &mut Files,
    home: usize,
    provider: Provider,
    request: &Generation,
) -> Result<AuthReceipt> {
    let generation = selected_generation(files, home, provider, request)?;
    let bytes =
        Zeroizing::new(files.read(generation.config, provider.credential(), AUTH_LIMIT, true)?);
    let text = std::str::from_utf8(&bytes).map_err(|_| Failure::refused("encoding"))?;
    let value: &serde_json::value::RawValue =
        serde_json::from_str(text).map_err(|_| Failure::refused("shape"))?;
    need(value.get().starts_with('{'), "shape")?;
    Ok(AuthReceipt {
        version: 1,
        purpose: "reverie-plan-source-auth-v1",
        operation_id: request.operation.clone(),
        projection_digest: request.projection.clone(),
        account_id: request.account.clone(),
        provider,
        installed_auth_digest: generation.material.auth_digest,
        observed_auth_digest: digest(&bytes),
        auth: text.to_owned(),
    })
}

#[derive(Serialize)]
#[serde(untagged)]
enum Receipt {
    Home(HomeReceipt),
    Context(ContextReceipt),
    Auth(AuthReceipt),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeReceipt {
    version: u8,
    purpose: &'static str,
    home_dev: String,
    home_ino: String,
    uid: u32,
    gid: u32,
}

#[derive(Serialize)]
struct ContextReceipt {
    version: u8,
    purpose: &'static str,
    provider: Provider,
    context: Context,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthReceipt {
    version: u8,
    purpose: &'static str,
    operation_id: String,
    projection_digest: String,
    account_id: String,
    provider: Provider,
    installed_auth_digest: String,
    observed_auth_digest: String,
    auth: String,
}

impl Drop for AuthReceipt {
    fn drop(&mut self) {
        self.auth.zeroize();
    }
}
