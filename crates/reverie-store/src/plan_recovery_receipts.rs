//! Persist verification of a completed legacy move without granting authority
//! to repeat its launch or treating the move record alone as confirmation.
use crate::{
    StoreError, StoreFault,
    error::finalized,
    private_document::{Document, Snapshot},
    private_fs::{Directory, private_stamp},
};
use reverie_contracts::js_json::{self, Object, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::DirBuilder,
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

type Result<T> = std::result::Result<T, Failure>;

const INVALID: &str = "Noncanonical or invalid private recovery receipt";
const ORPHAN: &str = "Orphan recovery acknowledgement";
const MISSING: &str = "Missing pending native recovery transaction";

#[derive(Debug)]
pub enum Failure {
    Store(StoreError),
    Invalid(&'static str),
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(error) => write!(
                output,
                "Private plan recovery receipt is unavailable ({error})"
            ),
            Self::Invalid(message) => output.write_str(message),
        }
    }
}

pub enum Action {
    Inspect,
    Pending,
    Confirm,
}

struct Location {
    root: PathBuf,
    lock: String,
    pending: String,
    verified: String,
}

/// Sidecar reads share the private directory pinned by the journal reader.
pub(crate) struct JournalReceiptReader<'a> {
    root: &'a Directory,
    journal: &'a str,
}

impl<'a> JournalReceiptReader<'a> {
    pub(crate) fn new(root: &'a Directory, journal: &'a str) -> Self {
        Self { root, journal }
    }

    pub(crate) fn inspect(&self, id: &[u16], records: &[&str]) -> Result<bool> {
        validate_id(id)?;
        Location::for_journal(self.root.path(), self.journal, id).inspect_in(self.root, id, records)
    }
}

pub fn apply(file: &Path, id: Vec<u16>, action: Action, record: Option<&str>) -> Result<bool> {
    validate_id(&id)?;
    let location = Location::new(file, &id)?;
    match action {
        Action::Inspect => location.inspect(&id, record.as_slice()),
        Action::Pending => location.write(&id, None),
        Action::Confirm => {
            let expected = digest(record.ok_or(Failure::Invalid(MISSING))?, &id)?;
            location.write(&id, Some(&expected))
        }
    }
}

/// Read one durable acknowledgement against encodings of the same journal row.
pub(crate) fn inspect_journal(file: &Path, id: &[u16], same_row: &[&str]) -> Result<bool> {
    validate_id(id)?;
    Location::new(file, id)?.inspect(id, same_row)
}

fn validate_id(id: &[u16]) -> Result<()> {
    if id.is_empty() || id.len() > 100 {
        return Err(Failure::Invalid(INVALID));
    }
    Ok(())
}

fn digest(record: &str, id: &[u16]) -> Result<String> {
    if record.len() > reverie_core::plan_move::MAX_JOURNAL_BYTES as usize {
        return Err(Failure::Invalid(MISSING));
    }
    let Ok(Value::Object(value)) = js_json::parse_unique(record, 128) else {
        return Err(Failure::Invalid(MISSING));
    };
    if !equals(&value, "id", id)
        || !ascii_equals(&value, "phase", "completed")
        || !ascii_equals(&value, "recoveryAction", "adopt-existing")
    {
        return Err(Failure::Invalid(MISSING));
    }
    Ok(format!("{:x}", Sha256::digest(record.as_bytes())))
}

impl Location {
    fn new(file: &Path, id: &[u16]) -> Result<Self> {
        let file = std::path::absolute(file).map_err(StoreError::io)?;
        let invalid = || StoreError::Refused(StoreFault::InvalidPath);
        let leaf = file
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(invalid)?;
        Ok(Self::for_journal(
            file.parent().ok_or_else(invalid)?,
            leaf,
            id,
        ))
    }

    fn for_journal(root: &Path, leaf: &str, id: &[u16]) -> Self {
        let hash = Sha256::digest(String::from_utf16_lossy(id).as_bytes());
        let stem = format!("{leaf}.recovery-{hash:x}");
        Self {
            root: root.to_owned(),
            lock: format!("{leaf}.lock"),
            pending: format!("{stem}.pending.json"),
            verified: format!("{stem}.verified.json"),
        }
    }

    fn document<'a>(&'a self, name: &'a str) -> Document<'a> {
        Document {
            name,
            lock: &self.lock,
            temporary: ".plan-recovery-",
            bound: 4096,
            stamp: private_stamp,
        }
    }

    fn inspect(&self, id: &[u16], records: &[&str]) -> Result<bool> {
        let directory = match Directory::open_owner_writable(&self.root) {
            Ok(directory) => directory,
            Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        };
        let result = self.inspect_in(&directory, id, records);
        let custody = finalized(directory.check(), directory.close());
        custody?;
        result
    }

    fn inspect_in(&self, directory: &Directory, id: &[u16], records: &[&str]) -> Result<bool> {
        // Verification is written after the immutable pending marker. Reading
        // it first avoids inventing an orphan during a concurrent first write.
        let verified = self.document(&self.verified).load(directory)?;
        let pending = self.document(&self.pending).load(directory)?;
        let pair = Receipts::decode(&pending, &verified, id)?;
        let Some(actual) = pair.verified else {
            return Ok(false);
        };
        for record in records {
            if actual == digest(record, id)? {
                return Ok(true);
            }
        }
        if records.is_empty() {
            return Ok(false);
        }
        Err(Failure::Invalid(
            "Recovery acknowledgement differs from terminal journal",
        ))
    }

    fn write(&self, id: &[u16], digest: Option<&str>) -> Result<bool> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.root)
            .map_err(StoreError::io)?;
        let pending = self.document(&self.pending);
        let verified = self.document(&self.verified);
        let directory = Directory::open_owner_writable(&self.root)?;
        let mut refusal = None;
        let result = pending.transact(directory, Duration::from_secs(5), |dir, lock, attempted| {
            let initial = pending.load(dir)?;
            let final_receipt = verified.load(dir)?;
            let command =
                Receipts::decode(&initial, &final_receipt, id).and_then(|pair| pair.write(digest));
            match command {
                Ok(Write::Keep) => dir.sync(),
                Ok(Write::Pending) => {
                    pending.replace(dir, lock, &initial, &encode(id, None), attempted)
                }
                Ok(Write::Confirm(hash)) => verified.replace(
                    dir,
                    lock,
                    &final_receipt,
                    &encode(id, Some(hash)),
                    attempted,
                ),
                Err(error) => {
                    refusal = Some(error);
                    Ok(())
                }
            }
        });
        result?;
        match refusal {
            Some(error) => Err(error),
            None => Ok(true),
        }
    }
}

struct Receipts {
    pending: bool,
    verified: Option<String>,
}

enum Write<'a> {
    Keep,
    Pending,
    Confirm(&'a str),
}

impl Receipts {
    fn decode(pending: &Snapshot, verified: &Snapshot, id: &[u16]) -> Result<Self> {
        let pending = pending
            .existing()
            .map(|wire| decode(wire, id, false))
            .transpose()?
            .is_some();
        let verified = verified
            .existing()
            .map(|wire| decode(wire, id, true))
            .transpose()?
            .flatten();
        if !pending && verified.is_some() {
            return Err(Failure::Invalid(ORPHAN));
        }
        Ok(Self { pending, verified })
    }

    fn write(self, digest: Option<&str>) -> Result<Write<'_>> {
        match (self.pending, self.verified, digest) {
            (false, _, Some(_)) => Err(Failure::Invalid(MISSING)),
            (true, Some(actual), Some(expected)) if actual != expected => {
                Err(Failure::Invalid("Conflicting recovery acknowledgement"))
            }
            (true, None, Some(hash)) => Ok(Write::Confirm(hash)),
            (false, _, None) => Ok(Write::Pending),
            _ => Ok(Write::Keep),
        }
    }
}

fn decode(wire: &[u8], id: &[u16], verified: bool) -> Result<Option<String>> {
    let invalid = || Failure::Invalid(INVALID);
    let text = std::str::from_utf8(wire).map_err(|_| invalid())?;
    let Ok(Value::Object(value)) = js_json::parse_unique(text, 2) else {
        return Err(invalid());
    };
    let hash = if verified {
        Some(read_digest(value.get("recordDigest")).ok_or_else(invalid)?)
    } else {
        None
    };
    if wire != encode(id, hash.as_deref()) {
        return Err(invalid());
    }
    Ok(hash)
}

fn read_digest(value: Option<&Value>) -> Option<String> {
    let Some(Value::String(units)) = value else {
        return None;
    };
    let digest = String::from_utf16(units).ok()?;
    (digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then_some(digest)
}

fn encode(id: &[u16], hash: Option<&str>) -> Vec<u8> {
    let mut receipt = Object::default();
    receipt.set("version", Value::Number(1.0));
    receipt.set("id", Value::String(id.to_vec()));
    if let Some(hash) = hash {
        receipt.set("recordDigest", Value::String(hash.encode_utf16().collect()));
    }
    let mut encoded = String::new();
    js_json::stringify(&Value::Object(receipt), &mut encoded);
    encoded.into_bytes()
}

fn equals(row: &Object, key: &str, expected: &[u16]) -> bool {
    matches!(row.get(key), Some(Value::String(actual)) if actual == expected)
}

fn ascii_equals(row: &Object, key: &str, expected: &str) -> bool {
    matches!(row.get(key), Some(Value::String(actual)) if actual.iter().copied().eq(expected.encode_utf16()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_storage::instruction_temporary_name;
    use std::fs;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
            DirBuilder::new().mode(0o700).create(&root).unwrap();
            Self(root)
        }

        fn journal(&self) -> PathBuf {
            self.0.join("moves.json")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn legacy_name_and_receipt_bytes_survive_and_bind_the_same_terminal_record() {
        let fixture = Fixture::new();
        let file = fixture.journal();
        let id = "../legacy/move".encode_utf16().collect::<Vec<_>>();
        let wire = r#"{"id":"../legacy/move","phase":"completed","recoveryAction":"adopt-existing","error":"\udfff"}"#;
        let check = || apply(&file, id.clone(), Action::Inspect, Some(wire)).unwrap();
        assert!(!check());
        assert!(apply(&file, id.clone(), Action::Confirm, Some(wire)).is_err());
        apply(&file, id.clone(), Action::Pending, None).unwrap();
        assert!(!check());
        let location = Location::new(&file, &id).unwrap();
        assert!(location.pending.starts_with("moves.json.recovery-"));
        assert_eq!(
            fs::read(fixture.0.join(&location.pending)).unwrap(),
            br#"{"version":1,"id":"../legacy/move"}"#
        );
        apply(&file, id.clone(), Action::Confirm, Some(wire)).unwrap();
        apply(&file, id.clone(), Action::Confirm, Some(wire)).unwrap();
        assert!(check());
        let different = wire.replace("dfff", "dffe");
        let bad = apply(&file, id.clone(), Action::Inspect, Some(&different)).unwrap_err();
        assert_eq!(
            bad.to_string(),
            "Recovery acknowledgement differs from terminal journal"
        );
        let bad = apply(&file, id.clone(), Action::Confirm, Some(&different)).unwrap_err();
        assert_eq!(bad.to_string(), "Conflicting recovery acknowledgement");
        fs::remove_file(fixture.0.join(&location.pending)).unwrap();
        assert_eq!(
            apply(&file, id, Action::Inspect, None)
                .unwrap_err()
                .to_string(),
            ORPHAN
        );
    }

    #[test]
    fn canonical_receipts_distinguish_utf16_ids_that_have_the_same_legacy_filename() {
        let fixture = Fixture::new();
        let file = fixture.journal();
        let first = vec![0xd800];
        let other = vec![0xd801];
        assert_eq!(
            Location::new(&file, &first).unwrap().pending,
            Location::new(&file, &other).unwrap().pending
        );
        apply(&file, first, Action::Pending, None).unwrap();
        assert_eq!(
            apply(&file, other, Action::Pending, None)
                .unwrap_err()
                .to_string(),
            INVALID
        );
    }
}
