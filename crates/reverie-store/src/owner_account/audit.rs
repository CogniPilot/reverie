//! Append account audit records in the installed JSON-lines format.
use super::{fields::Fields, invalid};
use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    private_fs::{CloseRole, Directory, close, owned_stamp},
};
use chrono::{DateTime, SecondsFormat};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

const MAX_RECORD_BYTES: usize = 16 * 1024;
const ACCOUNT_AUDIT: &str = "owner-auth-audit.jsonl";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    event: String,
    now_ms: u64,
    detail: Fields,
}

#[derive(Serialize)]
struct Record<E> {
    at: String,
    #[serde(flatten)]
    event: E,
}

#[derive(Serialize)]
struct PairedEvent<'a> {
    event: &'a str,
    #[serde(flatten)]
    detail: &'a Fields,
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum CredentialEvent<'a> {
    OwnerSetup {
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    OwnerBootstrapped {
        actor: &'a str,
        username: &'a str,
        replaced: bool,
        policy: super::Policy,
    },
    PasswordReset {
        actor: &'a str,
    },
    OfficeAccountCreated {
        actor: &'a str,
        person: &'a str,
        role: &'static str,
    },
    OfficeAccountUpdated {
        actor: &'a str,
        person: &'a str,
        fields: &'a [&'static str],
    },
    OfficeAccountReset {
        actor: &'a str,
        person: &'a str,
    },
    LoginOk {
        restricted: bool,
        remembered: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        method: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    LoginFailed {
        reason: &'static str,
        bucket: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    PasswordOkSecondFactorRequired {
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    SecondFactorFailed {
        reason: &'static str,
        bucket: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    OneTimePasswordExpired {
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    PasswordChanged {
        kept_device: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    PasswordChangeFailed {
        reason: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    LogoutEverywhere {
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    TotpEnabled {
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    TotpReplaced {
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    TotpDisabled {
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    RecoveryRegenerated {
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    TotpReplaceFailed(FactorFailure),
    TotpEnrolFailed(FactorFailure),
    TotpDisableFailed(FactorFailure),
    RecoveryRegenerateFailed(FactorFailure),
    DeviceRevoked {
        device: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
    LockoutStarted {
        bucket: &'a str,
        until: String,
        lockouts: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        ip: Option<std::net::IpAddr>,
    },
}

#[derive(Serialize)]
pub struct FactorFailure {
    pub reason: &'static str,
    pub bucket: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<std::net::IpAddr>,
}

pub fn timestamp(now_ms: u64) -> Result<String> {
    let signed = i64::try_from(now_ms).map_err(|_| invalid())?;
    Ok(DateTime::from_timestamp_millis(signed)
        .ok_or_else(invalid)?
        .to_rfc3339_opts(SecondsFormat::Millis, true))
}

pub fn append_request(path: &Path, wire: &str) -> Result<()> {
    need(wire.len() <= MAX_RECORD_BYTES, StoreFault::StoreBound)?;
    let request: Request = serde_json::from_str(wire).map_err(|_| invalid())?;
    need(
        (1..=64).contains(&request.event.len())
            && request
                .event
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
            && !request.detail.contains_key("at")
            && !request.detail.contains_key("event"),
        StoreFault::StoreBound,
    )?;
    append(
        path,
        request.now_ms,
        PairedEvent {
            event: &request.event,
            detail: &request.detail,
        },
    )
}

pub fn append_credential(
    root: &Path,
    scope: &str,
    now_ms: u64,
    event: CredentialEvent<'_>,
) -> Result<()> {
    need(
        scope == "owner" || (scope.len() == 36 && uuid::Uuid::parse_str(scope).is_ok()),
        StoreFault::InvalidPath,
    )?;
    let path = super::office_identity::account_path(root, scope).with_file_name(ACCOUNT_AUDIT);
    append(&path, now_ms, event)
}

fn append(path: &Path, now_ms: u64, event: impl Serialize) -> Result<()> {
    let mut line = serde_json::to_vec(&Record {
        at: timestamp(now_ms)?,
        event,
    })
    .map_err(|_| invalid())?;
    need(
        line.len() < MAX_RECORD_BYTES && !line.contains(&b'\n') && !line.contains(&b'\r'),
        StoreFault::StoreBound,
    )?;
    line.push(b'\n');
    need(path.is_absolute(), StoreFault::InvalidPath)?;
    let leaf = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.ends_with(".jsonl"))
        .ok_or_else(invalid)?;
    let root = path
        .parent()
        .ok_or_else(invalid)?
        .canonicalize()
        .map_err(StoreError::io)?;
    let directory = Directory::open_owner_writable(&root)?;
    let written = append_line(&directory, leaf, &line);
    finalized(finalized(written, directory.check()), directory.close())
}

fn append_line(directory: &Directory, leaf: &str, line: &[u8]) -> Result<()> {
    let new_file = directory.stamp(leaf)?.is_none();
    let mut file = directory.open_append(leaf)?;
    let result = (|| {
        let stamp = owned_stamp(&file)?;
        need(stamp.allows_owner_append(), StoreFault::PrivateFile)?;
        let same_entry = || -> Result<bool> {
            Ok(directory
                .stamp(leaf)?
                .is_some_and(|current| current.same_inode(&stamp)))
        };
        need(same_entry()?, StoreFault::FileRebound)?;
        let repaired = repair_tail(&mut file, line)?;
        let line = repaired.as_deref().unwrap_or(line);
        // One O_APPEND write keeps concurrent records intact. Never replay a short write.
        let length = file.write(line).map_err(StoreError::io)?;
        need(length == line.len(), StoreFault::Io)?;
        file.sync_data().map_err(StoreError::io)?;
        if new_file {
            directory.sync()?;
        }
        need(same_entry()?, StoreFault::FileRebound)
    })();
    finalized(result, close(file, CloseRole::Data, directory.path()))
}

fn repair_tail(file: &mut File, line: &[u8]) -> Result<Option<Vec<u8>>> {
    if file.metadata().map_err(StoreError::io)?.len() == 0 {
        return Ok(None);
    }
    file.seek(SeekFrom::End(-1)).map_err(StoreError::io)?;
    let mut last = [0];
    file.read_exact(&mut last).map_err(StoreError::io)?;
    if last == [b'\n'] {
        return Ok(None);
    }
    // Preserve an earlier partial record and keep the next record separately readable.
    let mut framed = Vec::with_capacity(line.len() + 1);
    framed.push(b'\n');
    framed.extend_from_slice(line);
    Ok(Some(framed))
}
