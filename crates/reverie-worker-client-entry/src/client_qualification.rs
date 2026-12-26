//! Native installed capsule and credential readback roles.
use crate::{
    bounded_process,
    install::{Failure, Result},
};
use reverie_worker_client_manifest::{
    CredentialReadback, NODE, NODE_MAJOR, Observation, PREFIX, Readback, inspect, valid_digest,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    time::Duration,
};
use tokio::process::Command;
use zeroize::Zeroizing;

pub(super) enum Request {
    Help,
    Status(String),
    CredentialStatus(String),
}

pub(super) fn arguments(raw: &[OsString]) -> Option<Result<Request>> {
    if raw.first().is_none_or(|value| value != "worker-client") {
        return None;
    }
    let role = raw.get(1)?.to_str()?;
    let request = match role {
        "--help" | "-h" if raw.len() == 2 => return Some(Ok(Request::Help)),
        "status" => Request::Status,
        "credential-status" => Request::CredentialStatus,
        _ => return None,
    };
    Some(match raw {
        [_, _, flag, digest] if flag == "--expected-digest" => digest
            .to_str()
            .filter(|value| valid_digest(value))
            .map(|value| request(value.to_owned()))
            .ok_or_else(|| Failure::refused("capsule-arguments")),
        _ => Err(Failure::refused("capsule-arguments")),
    })
}

pub(super) fn installed(digest: &str) -> Result<Observation> {
    let capsule =
        inspect(Path::new(PREFIX), digest).map_err(|error| Failure::new("capsule-files", error))?;
    capsule
        .require_installed()
        .map_err(|error| Failure::new("capsule-owner", error))?;
    Ok(capsule)
}

pub(super) fn qualify(digest: &str) -> Result<Readback> {
    let capsule = installed(digest)?;
    let mut command = Command::new(NODE);
    command.env_clear().current_dir("/").arg("--version");
    let output = bounded_process::run(command, Duration::from_secs(3), 128)?;
    let major = node_major(&output.stdout)
        .filter(|version| *version == NODE_MAJOR)
        .ok_or_else(|| Failure::refused("capsule-node-version"))?;
    capsule
        .require_installed()
        .map_err(|error| Failure::new("capsule-current", error))?;
    Ok(capsule.readback(major))
}

fn node_major(output: &[u8]) -> Option<u8> {
    let version = std::str::from_utf8(output)
        .ok()?
        .strip_prefix('v')?
        .strip_suffix('\n')?;
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    parts.next()?.parse::<u32>().ok()?;
    parts.next()?.parse::<u32>().ok()?;
    parts.next().is_none().then_some(major)
}

pub(super) fn run(request: Request) -> Result<()> {
    match request {
        Request::Help => {
            writeln!(io::stdout().lock(), "Usage: reverie worker-client <status|credential-status> --expected-digest <sha256>\n\nVerify the installed worker client or report the private credential's digest.")
                .map_err(|error| Failure::new("capsule-help", error))
        }
        Request::Status(digest) => write(&qualify(&digest)?),
        Request::CredentialStatus(digest) => {
            qualify(&digest)?;
            let session = crate::install::session()?;
            let token = Zeroizing::new(reverie_office_cli::selected_worker_identity()
                .map_err(|_| Failure::refused("credential-custody"))?
                .ok_or_else(|| Failure::refused("credential-custody"))?);
            let token_digest = format!("{:x}", Sha256::digest(token.as_bytes()));
            let receipt = CredentialReadback::new(digest, session, token_digest)
                .map_err(|error| Failure::new("credential-readback", error))?;
            write(&receipt)
        }
    }
}

fn write(receipt: &impl Serialize) -> Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, receipt)
        .map_err(|error| Failure::new("capsule-readback", error))?;
    writeln!(output)
        .and_then(|()| output.flush())
        .map_err(|error| Failure::new("capsule-write", error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_the_exact_native_readback_arguments_and_version() {
        let digest = "a".repeat(64);
        let mut args = ["worker-client", "status", "--expected-digest", &digest]
            .map(OsString::from)
            .to_vec();
        assert!(matches!(arguments(&args), Some(Ok(Request::Status(_)))));
        args.push("--elsewhere".into());
        assert!(matches!(arguments(&args), Some(Err(_))));
        assert_eq!(node_major(b"v22.23.3\n"), Some(22));
        assert_eq!(node_major(b"surprise v22.23.3\n"), None);
        assert_eq!(node_major(b"v22.23.3 extra\n"), None);
    }
}
