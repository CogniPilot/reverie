//! Kokoro and the speech service, kept running while the office runs.
//!
//! They were started once and never again, so voice stayed down from its first failure until the next container
//! start. Now the start hands them to a small supervisor, this same executable in `--supervise-voice` mode, before it
//! becomes the office. The supervisor starts each again with the container runtime's backoff (5 seconds, doubling up
//! to 5 minutes, from 5 seconds again once it has run for 10 minutes) and publishes what each is doing in the same
//! form as the runtime's board, in a private file the office reads (`REVERIE_VOICE_STATUS_FILE`). It ends, and ends
//! its services, once the office has ended. Neither service can end the office.
// The backoff is the container runtime's own, shared so both supervisors wait alike.
#[path = "../../model/backoff.rs"]
mod backoff;

use backoff::{Backoff, STABLE};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const MODE: &str = "--supervise-voice";
pub(super) const STATUS_FILE: &str = "REVERIE_VOICE_STATUS_FILE";
/// The process that becomes the office, so the supervisor knows when it has ended.
const OFFICE: &str = "REVERIE_VOICE_OFFICE_PID";
/// How often a running service and the office are looked at.
const POLL: Duration = Duration::from_millis(250);
/// How long a service may take to stop once asked.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// One supervised service: the name it is shown under and its executable.
pub(super) struct Part {
    pub(super) name: &'static str,
    pub(super) executable: PathBuf,
}

/// Where the supervisor publishes: beside the container runtime's own board when there is one (its private
/// directory, removed with it), otherwise in a new private directory under the temporary directory.
pub(super) fn status_file() -> io::Result<PathBuf> {
    if let Some(board) = std::env::var_os("REVERIE_RUNTIME_STATUS_FILE").map(PathBuf::from)
        && board.is_absolute()
        && let Some(directory) = board.parent()
        && directory.is_dir()
    {
        return Ok(directory.join("voice.json"));
    }
    let mut random = [0_u8; 12];
    getrandom::getrandom(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let directory = std::env::temp_dir().join(format!("reverie-voice-{suffix}"));
    DirBuilder::new().mode(0o700).create(&directory)?;
    Ok(directory.join("voice.json"))
}

/// The supervisor's command: `MODE name=executable ...`. The caller adds the office's environment.
pub(super) fn command(parts: &[Part], status: &Path) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(MODE)
        .env(STATUS_FILE, status)
        .env(OFFICE, std::process::id().to_string())
        .stdin(Stdio::null());
    for part in parts {
        let mut argument = OsString::from(part.name);
        argument.push("=");
        argument.push(&part.executable);
        command.arg(argument);
    }
    Ok(command)
}

fn epoch_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |elapsed| {
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    })
}

/// The published state of each service, in the runtime board's form.
struct Board {
    path: PathBuf,
    parts: Mutex<BTreeMap<String, Value>>,
}
impl Board {
    fn set(&self, name: &str, state: Value) {
        let parts = {
            let mut parts = self
                .parts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            parts.insert(name.to_owned(), state);
            parts.clone()
        };
        let snapshot = json!({"updatedAt": epoch_ms(SystemTime::now()), "parts": parts});
        let temporary = self.path.with_extension("json.tmp");
        // A write that fails leaves the previous one; the office judges its age.
        if fs::write(&temporary, format!("{snapshot}\n")).is_ok() {
            let _ = fs::rename(&temporary, &self.path);
        }
    }
}

/// Whether the office that started the supervisor has ended.
struct Office(nix::unistd::Pid);
impl Office {
    fn ended(&self) -> bool {
        nix::unistd::getppid() != self.0
    }
    /// Sleeps for `wait`, or less if the office ends first. True when it ended.
    fn ends_within(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if self.ended() {
                return true;
            }
            thread::sleep(POLL.min(until.saturating_duration_since(Instant::now())));
        }
        self.ended()
    }
}

fn stop(child: &mut Child) {
    if let Ok(id) = i32::try_from(child.id()) {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(id),
            nix::sys::signal::Signal::SIGTERM,
        );
    }
    let until = Instant::now() + STOP_WAIT;
    while Instant::now() < until {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        thread::sleep(POLL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// How one run of a service ended: `None` when the office ended.
fn attempt(part: &Part, board: &Board, office: &Office) -> Option<String> {
    board.set(part.name, json!({"state": "starting"}));
    let mut child = match Command::new(&part.executable).stdin(Stdio::null()).spawn() {
        Ok(child) => child,
        Err(error) => return Some(format!("could not start: {error}")),
    };
    board.set(
        part.name,
        json!({"state": "running", "since": epoch_ms(SystemTime::now())}),
    );
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(format!("exited: {status}")),
            Ok(None) => {}
            Err(error) => return Some(format!("could not be waited for: {error}")),
        }
        if office.ends_within(POLL) {
            stop(&mut child);
            return None;
        }
    }
}

fn keep_running(part: &Part, board: &Board, office: &Office) {
    let mut backoff = Backoff::default();
    loop {
        let started = Instant::now();
        let Some(reason) = attempt(part, board, office) else {
            break;
        };
        if started.elapsed() >= STABLE {
            backoff.reset();
        }
        let wait = backoff.next();
        eprintln!(
            "reverie-start: {} {reason}; started again in {}s",
            part.name,
            wait.as_secs()
        );
        let now = SystemTime::now();
        board.set(
            part.name,
            json!({"state": "failing", "reason": reason, "failures": backoff.failures(),
                "nextTryAt": epoch_ms(now + wait), "since": epoch_ms(now)}),
        );
        if office.ends_within(wait) {
            break;
        }
    }
    board.set(part.name, json!({"state": "stopped"}));
}

fn parts(arguments: impl Iterator<Item = OsString>) -> Vec<Part> {
    arguments
        .filter_map(|argument| {
            let argument = argument.into_string().ok()?;
            let (name, executable) = argument.split_once('=')?;
            let name = ["kokoro", "speech"]
                .into_iter()
                .find(|known| *known == name)?;
            Some(Part {
                name,
                executable: PathBuf::from(executable),
            })
        })
        .collect()
}

/// The supervisor's main: runs until the office ends.
pub(super) fn supervise(arguments: impl Iterator<Item = OsString>) -> ExitCode {
    let Some(path) = std::env::var_os(STATUS_FILE).map(PathBuf::from) else {
        eprintln!("reverie-start: the voice supervisor has no status file");
        return ExitCode::FAILURE;
    };
    let board = Arc::new(Board {
        path,
        parts: Mutex::new(BTreeMap::new()),
    });
    let Some(office) = std::env::var(OFFICE)
        .ok()
        .and_then(|pid| pid.parse::<i32>().ok())
        .map(|pid| Arc::new(Office(nix::unistd::Pid::from_raw(pid))))
    else {
        eprintln!("reverie-start: the voice supervisor does not know the office");
        return ExitCode::FAILURE;
    };
    let threads: Vec<_> = parts(arguments)
        .into_iter()
        .map(|part| {
            let (board, office) = (Arc::clone(&board), Arc::clone(&office));
            thread::spawn(move || keep_running(&part, &board, &office))
        })
        .collect();
    for thread in threads {
        let _ = thread.join();
    }
    ExitCode::SUCCESS
}
