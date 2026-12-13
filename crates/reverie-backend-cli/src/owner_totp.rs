//! Private credential input for owner authenticator operations.
use reverie_store::{StoreFault, owner_account::totp};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};

const MAX_INPUT: usize = 4096;
type Result<T> = std::result::Result<T, ExitCode>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Verification {
    secret: String,
    code: String,
    now_ms: u64,
}

fn read<T: DeserializeOwned>() -> Result<T> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ExitCode::FAILURE)?;
    if bytes.len() > MAX_INPUT {
        return Err(ExitCode::from(2));
    }
    serde_json::from_slice(&bytes).map_err(|_| ExitCode::from(2))
}

fn command(args: &[OsString]) -> Result<Value> {
    match args {
        [mode] if mode == "secret" => totp::new_secret()
            .map(|secret| json!(secret))
            .map_err(|_| ExitCode::FAILURE),
        [mode] if mode == "pending" => {
            let input: Verification = read()?;
            Ok(json!(totp::match_step(
                &input.secret,
                &input.code,
                input.now_ms
            )))
        }
        [mode, path, wait] if mode == "consume" => {
            let wait = wait
                .to_str()
                .and_then(|value| value.parse().ok())
                .ok_or_else(|| ExitCode::from(2))?;
            let input = read()?;
            totp::consume(Path::new(path), Duration::from_millis(wait), &input)
                .map(|outcome| json!(outcome))
                .map_err(|error| {
                    if error.code() == StoreFault::LockBusy.code() {
                        ExitCode::from(75)
                    } else {
                        ExitCode::FAILURE
                    }
                })
        }
        _ => Err(ExitCode::from(2)),
    }
}

pub(super) fn entry(args: &[OsString]) -> ExitCode {
    match command(args) {
        Ok(value) => {
            let mut out = io::stdout().lock();
            if serde_json::to_writer(&mut out, &value).is_ok() && out.flush().is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(code) => code,
    }
}
