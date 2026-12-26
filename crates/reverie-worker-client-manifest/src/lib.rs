//! Canonical manifest and readback shared by the capsule producer and its readers.
use serde::{Deserialize, Serialize};
use std::fmt;

#[cfg(all(unix, feature = "observe"))]
mod inspect;
#[cfg(all(unix, feature = "observe"))]
pub use inspect::{Observation, inspect};

pub const PREFIX: &str = "/opt/reverie-worker-client";
pub const ENTRY: &str = "/opt/reverie-worker-client/bin/reverie";
pub const NODE: &str = "/opt/reverie-worker-client/bin/node";
pub const MAX_FILES: usize = 256;
pub const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: usize = 128 * 1024;
const MAX_READBACK_BYTES: usize = 4096;
const MANIFEST_PURPOSE: &str = "reverie-worker-client-v1";
const READBACK_PURPOSE: &str = "reverie-worker-client-readback-v1";
const CREDENTIAL_PURPOSE: &str = "reverie-worker-credential-readback-v1";
pub const NODE_MAJOR: u8 = 22;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Digest,
    ManifestDiffers,
    ManifestCanonical,
    ReadbackDiffers,
    ReadbackCanonical,
    ArtifactDiffers,
    DirectoryCustody,
    PathChanged,
    FileCustody,
    FileBound,
    FileUnavailable,
    FileChanged,
}

impl fmt::Display for Error {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(match self {
            Self::Digest => "Exact worker client manifest digest required",
            Self::ManifestDiffers => "Worker client manifest differs",
            Self::ManifestCanonical => "Canonical client manifest required",
            Self::ReadbackDiffers => "Worker client readback differs",
            Self::ReadbackCanonical => "Canonical worker readback required",
            Self::ArtifactDiffers => "Worker client artifact differs",
            Self::DirectoryCustody => "Worker client directory custody refused",
            Self::PathChanged => "Worker client path changed",
            Self::FileCustody => "Worker client file custody refused",
            Self::FileBound => "Worker client file bound exceeded",
            Self::FileUnavailable => "Worker client file unavailable",
            Self::FileChanged => "Worker client file changed",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    version: u8,
    purpose: String,
    entry: String,
    node: String,
    files: Vec<Entry>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub mode: u32,
}

impl Manifest {
    pub fn encode(files: Vec<Entry>) -> Result<Vec<u8>, Error> {
        Self {
            version: 1,
            purpose: MANIFEST_PURPOSE.into(),
            entry: ENTRY.into(),
            node: NODE.into(),
            files,
        }
        .canonical_bytes()
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(Error::FileBound);
        }
        let value: Self = serde_json::from_slice(bytes).map_err(|_| Error::ManifestCanonical)?;
        if value.canonical_bytes()?.as_slice() != bytes {
            return Err(Error::ManifestCanonical);
        }
        Ok(value)
    }

    pub fn files(&self) -> &[Entry] {
        &self.files
    }

    fn canonical_bytes(&self) -> Result<Vec<u8>, Error> {
        if self.version != 1
            || self.purpose != MANIFEST_PURPOSE
            || self.entry != ENTRY
            || self.node != NODE
            || !(4..=MAX_FILES).contains(&self.files.len())
            || !valid_files(&self.files)
        {
            return Err(Error::ManifestCanonical);
        }
        let bytes = serde_json::to_vec(self).map_err(|_| Error::ManifestCanonical)?;
        (bytes.len() <= MAX_MANIFEST_BYTES)
            .then_some(bytes)
            .ok_or(Error::FileBound)
    }
}

fn valid_files(files: &[Entry]) -> bool {
    files.iter().all(|file| {
        valid_path(&file.path)
            && valid_digest(&file.sha256)
            && file.bytes <= MAX_FILE_BYTES
            && matches!(file.mode, 0o444 | 0o555)
    }) && files.windows(2).all(|pair| pair[0].path < pair[1].path)
        && files.iter().map(|file| file.bytes).sum::<u64>() <= MAX_TOTAL_BYTES
        && [
            ("bin/node", 0o555),
            ("bin/reverie", 0o555),
            ("bin/reverie.mjs", 0o444),
            ("claude-hooks.json", 0o444),
        ]
        .iter()
        .all(|(name, mode)| {
            files
                .iter()
                .any(|file| file.path == *name && file.mode == *mode)
        })
}

fn valid_path(path: &str) -> bool {
    path.len() <= 512
        && (path == "claude-hooks.json"
            || matches!(path.split('/').next(), Some("bin" | "lib" | "notices")))
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(byte, b'@' | b'_' | b'+' | b'.' | b'=' | b'-')
                })
        })
}

pub fn valid_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Readback {
    version: u8,
    purpose: String,
    manifest_digest: String,
    entry_sha256: String,
    files_checked: u16,
    node_major: u8,
    owner_uid: u32,
}

impl Readback {
    pub fn installed(wire: &str, expected: &str) -> Result<Self, Error> {
        let value: Self = parse_readback(wire)?;
        if value.version != 1
            || value.purpose != READBACK_PURPOSE
            || value.node_major != NODE_MAJOR
            || value.owner_uid != 0
            || !(4..=MAX_FILES).contains(&usize::from(value.files_checked))
            || !valid_digest(&value.manifest_digest)
            || !valid_digest(&value.entry_sha256)
        {
            return Err(Error::ReadbackCanonical);
        }
        if value.manifest_digest != expected {
            return Err(Error::ReadbackDiffers);
        }
        Ok(value)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CredentialReadback {
    version: u8,
    purpose: String,
    manifest_digest: String,
    session_id: String,
    token_digest: String,
}

impl CredentialReadback {
    pub fn new(
        manifest_digest: String,
        session_id: String,
        token_digest: String,
    ) -> Result<Self, Error> {
        if !valid_digest(&manifest_digest)
            || !valid_digest(&token_digest)
            || !valid_session(&session_id)
        {
            return Err(Error::ReadbackCanonical);
        }
        Ok(Self {
            version: 1,
            purpose: CREDENTIAL_PURPOSE.into(),
            manifest_digest,
            session_id,
            token_digest,
        })
    }

    pub fn parse(wire: &str, digest: &str, session: &str) -> Result<Self, Error> {
        let value: Self = parse_readback(wire)?;
        if value.version != 1 || value.purpose != CREDENTIAL_PURPOSE {
            return Err(Error::ReadbackCanonical);
        }
        if value.manifest_digest != digest || value.session_id != session {
            return Err(Error::ReadbackDiffers);
        }
        Self::new(value.manifest_digest, value.session_id, value.token_digest)
    }
}

fn parse_readback<T: for<'de> Deserialize<'de> + Serialize>(wire: &str) -> Result<T, Error> {
    if wire.len() > MAX_READBACK_BYTES {
        return Err(Error::FileBound);
    }
    let wire = wire.strip_suffix('\n').unwrap_or(wire);
    let value = serde_json::from_str(wire).map_err(|_| Error::ReadbackCanonical)?;
    if serde_json::to_string(&value).map_err(|_| Error::ReadbackCanonical)? != wire {
        return Err(Error::ReadbackCanonical);
    }
    Ok(value)
}

fn valid_session(value: &str) -> bool {
    if value.len() != 36
        || !value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
    {
        return false;
    }
    matches!(
        value,
        "00000000-0000-0000-0000-000000000000" | "ffffffff-ffff-ffff-ffff-ffffffffffff"
    ) || matches!(value.as_bytes()[14], b'1'..=b'8')
        && matches!(value.as_bytes()[19], b'8' | b'9' | b'a' | b'b')
}
