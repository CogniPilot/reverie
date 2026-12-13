//! Private stdio transaction for the HTTP and host CLI owner-account writers.
use base64::{Engine, engine::general_purpose::STANDARD};
use reverie_store::{
    StoreError, StoreFault,
    owner_account::{self, MAX_ACCOUNT_BYTES, Operation, Policy},
};
use serde_json::json;
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};

type Result<T> = std::result::Result<T, StoreError>;

fn io_error(error: io::Error) -> StoreError {
    StoreError::Io {
        fault: StoreFault::Io,
        source: error,
    }
}

fn args(raw: &[OsString]) -> Option<(Operation, &Path, Duration)> {
    let [action, path, wait, rest @ ..] = raw else {
        return None;
    };
    let operation = match (action.to_str()?, rest) {
        ("edit", []) => Operation::Edit,
        ("claim", []) => Operation::Claim,
        ("repair-marker", [value]) => Operation::RepairMarker(Policy::parse(value.to_str()?)?),
        _ => return None,
    };
    let wait = wait.to_str()?.parse().ok()?;
    Some((operation, Path::new(path), Duration::from_millis(wait)))
}

fn read_update() -> Result<Option<Vec<u8>>> {
    let mut next = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_ACCOUNT_BYTES as u64 + 1)
        .read_to_end(&mut next)
        .map_err(io_error)?;
    if next.len() > MAX_ACCOUNT_BYTES {
        return Err(StoreError::Refused(StoreFault::StoreBound));
    }
    Ok((!next.is_empty()).then_some(next))
}

fn run(operation: Operation, path: &Path, wait: Duration) -> Result<()> {
    let edit = matches!(operation, Operation::Edit);
    let mut out = io::stdout().lock();
    let applied = owner_account::transact(path, operation, wait, |account| {
        if edit {
            let snapshot = json!({"snapshot": account.map(|bytes| STANDARD.encode(bytes))});
            writeln!(out, "{snapshot}")
                .and_then(|()| out.flush())
                .map_err(io_error)?;
        }
        read_update()
    })?;
    writeln!(out, "{}", if applied { "committed" } else { "skipped" })
        .and_then(|()| out.flush())
        .map_err(io_error)
}

pub(super) fn entry(raw: Vec<OsString>) -> ExitCode {
    let Some((operation, path, wait)) = args(&raw) else {
        return ExitCode::from(2);
    };
    match run(operation, path, wait) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.code() == StoreFault::LockBusy.code() => ExitCode::from(75),
        Err(_) => ExitCode::FAILURE,
    }
}
