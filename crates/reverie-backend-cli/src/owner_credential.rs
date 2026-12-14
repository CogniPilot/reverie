//! Private owner credential operations.
use super::password;
use reverie_store::{
    StoreError, StoreFault,
    owner_account::{
        credential_changes, devices, factor, login, manage_factor, retry, setup, status,
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};
use zeroize::Zeroizing;

const MAX_INPUT: usize = 32 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerLogin {
    request: login::Request,
    password: String,
}
type Result<T> = std::result::Result<T, ExitCode>;

fn read<T: DeserializeOwned>() -> Result<T> {
    let mut bytes = Zeroizing::new(Vec::new());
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

fn store_error(error: StoreError) -> ExitCode {
    if error.code() == StoreFault::LockBusy.code() {
        ExitCode::from(75)
    } else {
        ExitCode::FAILURE
    }
}

fn send(value: impl Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &value).map_err(|_| ExitCode::FAILURE)?;
    out.flush().map_err(|_| ExitCode::FAILURE)
}

fn command(args: &[OsString]) -> Result<()> {
    if let [mode] = args
        && mode == "password-policy"
    {
        return send(
            read::<setup::PolicyRequest>()?
                .check()
                .map_err(store_error)?,
        );
    }
    let [mode, path, wait] = args else {
        return Err(ExitCode::from(2));
    };
    let path = Path::new(path);
    let wait = wait
        .to_str()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| ExitCode::from(2))?;
    let wait = Duration::from_millis(wait);
    let selected = match mode.to_str() {
        Some("login-device") => {
            return send(login::lookup_device(path, &read()?).map_err(store_error)?);
        }
        Some("login") => {
            let input: OwnerLogin = read()?;
            let password = Zeroizing::new(input.password);
            return send(
                login::authenticate(path, wait, &input.request, |record| {
                    password::verify_installed(&password, record)
                })
                .map_err(store_error)?,
            );
        }
        Some("retry") => return send(retry::dispatch(path, wait, &read()?).map_err(store_error)?),
        Some("devices") => {
            return send(devices::dispatch(path, wait, &read()?).map_err(store_error)?);
        }
        Some("status") => return send(status::read(path, &read()?).map_err(store_error)?),
        Some("setup") => return send(setup::claim(path, wait, &read()?).map_err(store_error)?),
        Some("change-password") => {
            return send(
                credential_changes::change_password(path, wait, &read()?).map_err(store_error)?,
            );
        }
        Some("logout-everywhere") => {
            return send(
                credential_changes::sign_out_everywhere(path, wait, &read()?)
                    .map_err(store_error)?,
            );
        }
        Some("manage") => {
            return send(manage_factor::manage(path, wait, &read()?).map_err(store_error)?);
        }
        Some("consume-totp") => factor::Factor::Totp,
        Some("consume-recovery") => factor::Factor::Recovery,
        _ => return Err(ExitCode::from(2)),
    };
    send(factor::consume(path, wait, selected, &read()?).map_err(store_error)?)
}

pub(super) fn entry(args: &[OsString]) -> ExitCode {
    command(args).map_or_else(|error| error, |()| ExitCode::SUCCESS)
}
