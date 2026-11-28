use super::{backup, setting};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use nix::fcntl::{Flock, FlockArg};
use nix::libc;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

pub(super) struct Instance {
    data: PathBuf,
    console: PathBuf,
    username: OsString,
    password: OsString,
    /// Why the records could not be backed up before this version first started.
    backup_failure: Option<String>,
}

impl Instance {
    pub(super) fn prepare(data: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&data)?;
        // Serialize preparation on a shared volume without a lock file that a
        // restart could mistake for stale state. The lock ends before launch.
        let directory = File::open(&data)?;
        let _lock = Flock::lock(directory, FlockArg::LockExclusive)
            .map_err(|(_, error)| io::Error::from(error))?;
        let console = console_directory(&data);
        for path in [
            data.join("console"),
            data.join("backups"),
            data.join("tools"),
            data.join("accounts/claude"),
            data.join("accounts/codex"),
            PathBuf::from(setting("TMPDIR", "/tmp")),
            console.clone(),
        ] {
            fs::create_dir_all(path)?;
        }
        let backup_failure = prepare_version(&data, &console);
        let mut password = setting("REVERIE_PASSWORD", "");
        if password.is_empty() {
            password = credential(&data.join("owner-password"))?;
        }
        let username = setting("REVERIE_USERNAME", "owner");
        write_dotenv(&console.join(".env"), &username, &password)?;
        // The backend owns the account and its policy marker.
        Ok(Self {
            data,
            console,
            username,
            password,
            backup_failure,
        })
    }

    pub(super) fn data(&self) -> &Path {
        &self.data
    }

    pub(super) fn configure(&self, command: &mut Command, path: &OsStr) {
        command
            .env("REVERIE_DATA", &self.data)
            .env("REVERIE_DATA_DIR", &self.console)
            .env("REVERIE_USERNAME", &self.username)
            .env("REVERIE_PASSWORD", &self.password)
            .env("REVERIE_OWNER_SETUP", "1")
            .env(
                "CLAUDE_CONFIG_DIR",
                setting("CLAUDE_CONFIG_DIR", self.data.join("accounts/claude")),
            )
            .env(
                "CODEX_HOME",
                setting("CODEX_HOME", self.data.join("accounts/codex")),
            )
            .env("PATH", path);
        if let Some(failure) = &self.backup_failure {
            command.env("REVERIE_VERSION_BACKUP_FAILED", failure);
        }
    }
}

/// The console data directory of the instance at `data`.
pub(super) fn console_directory(data: &Path) -> PathBuf {
    PathBuf::from(setting("REVERIE_DATA_DIR", data.join("console")))
}

fn read_value(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(
            "office bootstrap state must be a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    while bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    Ok(bytes)
}

fn credential(path: &Path) -> io::Result<OsString> {
    let existing = read_value(path)?;
    if !existing.is_empty() {
        return Ok(OsString::from_vec(existing));
    }
    let generated = random_token::<18>()?;
    atomic_write(path, |file| writeln!(file, "{generated}"))?;
    eprintln!(
        "reverie-start: first start: internal runtime credential created; create your owner account in the browser"
    );
    Ok(generated.into())
}

fn random_token<const N: usize>() -> io::Result<String> {
    let mut random = [0; N];
    getrandom::getrandom(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(random))
}

/// Backs up the office's records when the image version changed since the last start. Nothing
/// here can stop the office from starting: a failure is logged, and returned so the office can
/// show it. The new version is recorded either way, so the backup is attempted once per change.
fn prepare_version(data: &Path, console: &Path) -> Option<String> {
    let marker = data.join(".image-version");
    let version = setting("REVERIE_VERSION", "dev");
    let previous = match read_value(&marker) {
        Ok(previous) => previous,
        Err(error) => {
            let failure = format!("the last version could not be read: {error}");
            eprintln!("reverie-start: no records backup: {failure}");
            return Some(failure);
        }
    };
    if previous == version.as_bytes() {
        return None;
    }
    let failure = (!previous.is_empty())
        .then(|| back_up(data, console, &previous, &version).err())
        .flatten();
    let recorded = atomic_write(&marker, |file| {
        file.write_all(version.as_bytes())?;
        file.write_all(b"\n")
    });
    if let Err(error) = recorded {
        eprintln!(
            "reverie-start: the new version could not be recorded ({error}); the next start backs up again"
        );
    }
    failure
}

fn back_up(data: &Path, console: &Path, previous: &[u8], version: &OsStr) -> Result<(), String> {
    let label = label(previous);
    let time = DateTime::<Utc>::from(SystemTime::now()).format("%Y%m%dT%H%M%S%.6fZ");
    match backup::records(console, &data.join("backups"), &label, &time.to_string()) {
        Ok(destination) => {
            eprintln!(
                "reverie-start: the office records of {label} were backed up to {}",
                destination.display()
            );
            Ok(())
        }
        Err(error) => {
            let failure = format!(
                "the office records of {label} could not be backed up before {} first started: {error}",
                version.to_string_lossy()
            );
            eprintln!("reverie-start: {failure}; the office starts anyway");
            Err(failure)
        }
    }
}

fn label(previous: &[u8]) -> String {
    String::from_utf8_lossy(previous)
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || "._-".contains(ch) {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// Writes the console's `.env` unless it already holds exactly these values, so a full disk
/// does not stop a start that has nothing new to write.
fn write_dotenv(path: &Path, username: &OsStr, password: &OsStr) -> io::Result<()> {
    let content = [
        &b"REVERIE_USERNAME="[..],
        username.as_bytes(),
        b"\nREVERIE_PASSWORD=",
        password.as_bytes(),
        b"\n",
    ]
    .concat();
    if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        && fs::read(path).is_ok_and(|existing| existing == content)
    {
        return Ok(());
    }
    atomic_write(path, |file| file.write_all(&content))
}

fn atomic_write(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing bootstrap state parent"))?;
    let temporary = parent.join(format!(".reverie-start-{}", random_token::<12>()?));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temporary)?;
    let published = write(&mut file)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, path));
    if published.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    published?;
    File::open(parent)?.sync_all()
}
