//! Private CLI adapter for the shared Office password implementation.
use base64::{Engine, prelude::BASE64_STANDARD};
use reverie_store::owner_account::password::{self, Cost, Record};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::{
    io::{self, Read, Write},
    process::ExitCode,
};
use zeroize::Zeroizing;

const MAX_INPUT: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request<'a> {
    Derive {
        password: &'a str,
        cost: Cost,
    },
    Verify {
        password: &'a str,
        #[serde(borrow)]
        record: Record<'a>,
    },
}

pub(super) fn verify_installed(encoded: &str, record: &RawValue) -> bool {
    BASE64_STANDARD
        .decode(encoded)
        .ok()
        .is_some_and(|bytes| password::verify_installed(&Zeroizing::new(bytes), record))
}

fn run(input: Request<'_>) -> Option<Value> {
    match input {
        Request::Derive { password, cost } => {
            let password = Zeroizing::new(BASE64_STANDARD.decode(password).ok()?);
            password::derive_installed(&password, cost)
        }
        Request::Verify { password, record } => {
            Some(json!(BASE64_STANDARD.decode(password).ok().is_some_and(
                |bytes| password::verify_record(&Zeroizing::new(bytes), record)
            )))
        }
    }
}

fn handle() -> Option<Value> {
    let mut input = Zeroizing::new(Vec::new());
    io::stdin()
        .lock()
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut input)
        .ok()?;
    if input.len() > MAX_INPUT {
        return None;
    }
    run(serde_json::from_slice(&input).ok()?)
}

pub(super) fn entry() -> ExitCode {
    let Some(value) = handle() else {
        return ExitCode::FAILURE;
    };
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &value).is_ok() && out.flush().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
