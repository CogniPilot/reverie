use super::super::{
    Failure, Result,
    args::Home,
    input::{Provider, decimal, relative, valid_digest, valid_uuid},
    need,
};
use std::ffi::OsString;

#[derive(Debug)]
pub(super) struct Request {
    pub(super) capsule: String,
    pub(super) home: Home,
    pub(super) read: Read,
}

#[derive(Debug)]
pub(super) enum Read {
    Home,
    Context {
        thread: String,
        provider: Provider,
        source: Source,
    },
    Auth {
        provider: Provider,
        generation: Generation,
    },
}

#[derive(Debug)]
pub(super) enum Source {
    Legacy(Option<Vec<String>>),
    Account(Home),
    Generation(Generation),
}

#[derive(Debug)]
pub(super) struct Generation {
    pub(super) operation: String,
    pub(super) projection: String,
    pub(super) account: String,
    pub(super) identity: Home,
    pub(super) context_digest: String,
}

pub(super) fn request(raw: &[OsString]) -> Option<Result<Request>> {
    if !matches!(raw, [group, role, ..] if group == "worker-client" && role == "plan-source-read") {
        return None;
    }
    Some(parse(raw))
}

fn parse(raw: &[OsString]) -> Result<Request> {
    let args = raw
        .iter()
        .map(|arg| arg.to_str().ok_or_else(|| Failure::refused("arguments")))
        .collect::<Result<Vec<_>>>()?;
    let [
        _,
        _,
        "--expected-digest",
        capsule,
        mode,
        dev,
        ino,
        provider,
        kind,
        operation,
        projection,
        account,
        thread,
        account_dev,
        account_ino,
        context_digest,
        config,
    ] = args.as_slice()
    else {
        return Err(Failure::refused("arguments"));
    };
    need(valid_digest(capsule), "arguments")?;
    let provider = match *provider {
        "anthropic" => Provider::Anthropic,
        "openai" => Provider::Openai,
        _ => return Err(Failure::refused("arguments")),
    };
    let account_identity = || identity(account_dev, account_ino);
    let generation = || {
        Generation::new(
            operation,
            projection,
            account,
            account_identity()?,
            context_digest,
        )
    };
    let read = match (*mode, *kind) {
        ("home", "legacy") => Read::Home,
        ("auth", "generation") => Read::Auth {
            provider,
            generation: generation()?,
        },
        ("context", kind) => {
            need(valid_uuid(thread), "arguments")?;
            let source = match kind {
                "legacy" => Source::Legacy(legacy(config)?),
                "account" => Source::Account(account_identity()?),
                "generation" => Source::Generation(generation()?),
                _ => return Err(Failure::refused("arguments")),
            };
            Read::Context {
                thread: (*thread).to_owned(),
                provider,
                source,
            }
        }
        _ => return Err(Failure::refused("arguments")),
    };
    Ok(Request {
        capsule: (*capsule).to_owned(),
        home: identity(dev, ino)?,
        read,
    })
}

fn identity(dev: &str, ino: &str) -> Result<Home> {
    Ok(Home {
        dev: decimal(dev, false)?,
        ino: decimal(ino, true)?,
    })
}

fn legacy(wire: &str) -> Result<Option<Vec<String>>> {
    if wire.is_empty() {
        return Ok(None);
    }
    need(wire.len() <= 8192, "arguments")?;
    let path: Vec<String> =
        serde_json::from_str(wire).map_err(|_| Failure::refused("arguments"))?;
    need(relative(&path), "arguments")?;
    Ok(Some(path))
}

impl Generation {
    fn new(
        operation: &str,
        projection: &str,
        account: &str,
        identity: Home,
        context_digest: &str,
    ) -> Result<Self> {
        need(
            valid_uuid(operation)
                && valid_digest(projection)
                && valid_digest(context_digest)
                && (1..=100).contains(&account.len())
                && account
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
            "arguments",
        )?;
        Ok(Self {
            operation: operation.to_owned(),
            projection: projection.to_owned(),
            account: account.to_owned(),
            identity,
            context_digest: context_digest.to_owned(),
        })
    }
}
