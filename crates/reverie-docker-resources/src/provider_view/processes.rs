use super::{REFUSED, Result, custody::bounded_text};
use nix::unistd::getuid;
use std::{collections::BTreeMap, fs, io, os::unix::fs::MetadataExt};

const MAX_PROCESSES: usize = 65_536;

pub(super) struct Process {
    pub(super) owner: u32,
    pub(super) parent: i32,
    pub(super) birth: u64,
    pub(super) name: String,
    pub(super) live: bool,
    pub(super) model_relay: bool,
    pub(super) terminal: Terminal,
}

#[derive(Default)]
pub(super) struct Terminal {
    group: i32,
    session: i32,
    tty: i32,
    foreground: i32,
}

impl Terminal {
    fn in_foreground(&self) -> bool {
        self.tty != 0 && self.group > 0 && self.group == self.foreground
    }

    fn same_terminal(&self, other: &Self) -> bool {
        self.identity()
            .is_some_and(|identity| other.identity() == Some(identity))
    }

    fn identity(&self) -> Option<TerminalIdentity> {
        (self.tty != 0 && self.session > 0).then_some(TerminalIdentity {
            session: self.session,
            tty: self.tty,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ProcessIdentity {
    pub(super) pid: i32,
    pub(super) birth: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TerminalIdentity {
    pub(super) session: i32,
    pub(super) tty: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ClaudeProcesses {
    pub(super) launcher: Option<ProcessIdentity>,
    pub(super) provider: ProcessIdentity,
    pub(super) terminal: TerminalIdentity,
}

fn missing(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(nix::libc::ESRCH)
}

fn census_ids() -> Result<impl Iterator<Item = Result<i32>>> {
    Ok(fs::read_dir("/proc")?.filter_map(|entry| {
        let name = match entry {
            Ok(entry) => entry.file_name(),
            Err(error) => return Some(Err(error.into())),
        };
        let name = name.to_str()?;
        if name.starts_with('0') || !name.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(name.parse::<i32>().map_err(|_| REFUSED))
    }))
}

pub(super) fn tmux_may_run() -> Result<bool> {
    let uid = getuid().as_raw();
    for id in census_ids()? {
        let id = id?;
        let path = format!("/proc/{id}");
        let matched = (|| -> io::Result<bool> {
            if fs::metadata(&path)?.uid() != uid {
                return Ok(false);
            }
            let raw = fs::read(format!("{path}/comm"))?;
            Ok(raw.starts_with(b"tmux"))
        })();
        match matched {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) if missing(&error) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

pub(super) fn birth(id: i32) -> Result<u64> {
    let path = format!("/proc/{id}");
    let uid = getuid().as_raw();
    if fs::metadata(&path)?.uid() != uid {
        return Err(REFUSED);
    }
    let process = stat(&bounded_text(format!("{path}/stat"), 8192)?, id, uid)?;
    if !process.live || fs::metadata(&path)?.uid() != uid {
        return Err(REFUSED);
    }
    Ok(process.birth)
}

pub(super) fn foreground_claude(id: i32, birth: u64) -> Result<ClaudeProcesses> {
    let root = sample(id)?.ok_or(REFUSED)?;
    let uid = getuid().as_raw();
    if !root.live || root.owner != uid || root.birth != birth {
        return Err(REFUSED);
    }
    let identity = ProcessIdentity { pid: id, birth };
    let terminal = root.terminal.identity().ok_or(REFUSED)?;
    if root.name == "claude" && root.terminal.in_foreground() {
        return Ok(ClaudeProcesses {
            launcher: None,
            provider: identity,
            terminal,
        });
    }
    if !matches!(root.name.as_str(), "bash" | "dash" | "sh") {
        return Err(REFUSED);
    }
    let rows = table()?;
    let provider = only_foreground_claude(&rows, &root.terminal, uid, id).ok_or(REFUSED)?;
    Ok(ClaudeProcesses {
        launcher: Some(identity),
        provider,
        terminal,
    })
}

fn only_foreground_claude(
    rows: &BTreeMap<i32, Process>,
    terminal: &Terminal,
    uid: u32,
    launcher: i32,
) -> Option<ProcessIdentity> {
    let mut candidates = rows.iter().filter(|(_, process)| {
        process.owner == uid
            && process.parent == launcher
            && process.live
            && process.name == "claude"
    });
    let (&pid, provider) = candidates.next()?;
    (candidates.next().is_none()
        && terminal.same_terminal(&provider.terminal)
        && provider.terminal.in_foreground())
    .then_some(ProcessIdentity {
        pid,
        birth: provider.birth,
    })
}

pub(super) fn original_exited(id: i32, birth: u64) -> Result<bool> {
    Ok(sample(id)?.is_none_or(|process| process.birth != birth || !process.live))
}

pub(super) fn terminal_is_clear(terminal: TerminalIdentity) -> Result<bool> {
    Ok(!table()?
        .values()
        .any(|process| process.live && process.terminal.identity() == Some(terminal)))
}

pub(super) fn has_fresh_conversation(
    original: ProcessIdentity,
    conversation: &str,
) -> Result<bool> {
    if birth(original.pid)? != original.birth {
        return Err(REFUSED);
    }
    let wire = bounded_text(format!("/proc/{}/cmdline", original.pid), 32 * 1024)?;
    let mut args = wire.strip_suffix('\0').ok_or(REFUSED)?.split('\0');
    args.next().ok_or(REFUSED)?;
    let mut matches = false;
    while let Some(arg) = args.next() {
        match arg.split('=').next() {
            Some("--session-id") => {
                if matches || arg != "--session-id" || args.next() != Some(conversation) {
                    return Ok(false);
                }
                matches = true;
            }
            Some("--resume" | "--continue" | "--fork-session" | "-r" | "-c") => return Ok(false),
            _ => {}
        }
    }
    Ok(matches && birth(original.pid)? == original.birth)
}

pub(super) fn table() -> Result<BTreeMap<i32, Process>> {
    let mut rows = BTreeMap::new();
    for id in census_ids()? {
        let id = id?;
        if rows.len() >= MAX_PROCESSES {
            return Err(REFUSED);
        }
        if let Some(process) = sample(id)? {
            rows.insert(id, process);
        }
    }
    Ok(rows)
}

fn sample(id: i32) -> Result<Option<Process>> {
    let path = format!("/proc/{id}");
    let uid = match fs::metadata(&path) {
        Ok(data) => data.uid(),
        Err(error) if missing(&error) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let raw = match bounded_text(format!("{path}/stat"), 8192) {
        Ok(text) => text,
        Err(error) if matches!(error.errno(), Some(nix::libc::ENOENT | nix::libc::ESRCH)) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut process = stat(&raw, id, uid)?;
    process.model_relay = fs::read_link(format!("{path}/exe"))
        .is_ok_and(|program| program == std::path::Path::new("/bin/reverie-model-relay"));
    Ok(Some(process))
}

fn stat(raw: &str, id: i32, owner: u32) -> Result<Process> {
    let (prefix, fields) = raw.rsplit_once(") ").ok_or(REFUSED)?;
    let (pid, name) = prefix.split_once(" (").ok_or(REFUSED)?;
    if pid.parse::<i32>().ok() != Some(id) {
        return Err(REFUSED);
    }
    let mut fields = fields.split_ascii_whitespace();
    let state = fields.next().ok_or(REFUSED)?;
    let parent = fields
        .next()
        .ok_or(REFUSED)?
        .parse::<i32>()
        .map_err(|_| REFUSED)?;
    let mut terminal_field = || {
        fields
            .next()
            .and_then(|field| field.parse().ok())
            .ok_or(REFUSED)
    };
    let terminal = Terminal {
        group: terminal_field()?,
        session: terminal_field()?,
        tty: terminal_field()?,
        foreground: terminal_field()?,
    };
    let birth = fields
        .nth(13)
        .ok_or(REFUSED)?
        .parse::<u64>()
        .map_err(|_| REFUSED)?;
    if parent < 0 || birth == 0 || state.len() != 1 {
        return Err(REFUSED);
    }
    Ok(Process {
        owner,
        parent,
        birth,
        name: name.to_owned(),
        live: !matches!(state, "Z" | "X" | "x"),
        model_relay: false,
        terminal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_start_is_bound_to_the_exact_pid_and_close_paren() {
        let line = format!(
            "208 (a name ) with spaces) S 2 {} 4632 0",
            "0 ".repeat(17).trim_end()
        );
        let parsed = stat(&line, 208, 1000).unwrap();
        assert_eq!(parsed.name, "a name ) with spaces");
        assert_eq!(parsed.parent, 2);
        assert_eq!(parsed.birth, 4632);
        assert!(stat(&line, 209, 1000).is_err());
        assert!(!stat(&line.replace(") S ", ") Z "), 208, 1000).unwrap().live);
    }

    #[test]
    fn a_launcher_needs_one_foreground_claude_on_its_own_terminal() {
        let terminal = Terminal {
            group: 20,
            session: 20,
            tty: 34816,
            foreground: 30,
        };
        let child = |pid, tty, foreground, owner| {
            let stat_line = format!(
                "{pid} (claude) S 20 30 20 {tty} {foreground} {} 100 0",
                "0 ".repeat(13)
            );
            stat(&stat_line, pid, owner).unwrap()
        };
        let mut rows = BTreeMap::from([(30, child(30, 34816, 30, 1000))]);
        assert_eq!(
            only_foreground_claude(&rows, &terminal, 1000, 20),
            Some(ProcessIdentity {
                pid: 30,
                birth: 100
            })
        );
        rows.insert(31, child(31, 34816, 30, 1000));
        assert_eq!(only_foreground_claude(&rows, &terminal, 1000, 20), None);
        rows.remove(&31);
        rows.insert(30, child(30, 34817, 30, 1000));
        assert_eq!(only_foreground_claude(&rows, &terminal, 1000, 20), None);
        rows.insert(30, child(30, 34816, 20, 1000));
        assert_eq!(only_foreground_claude(&rows, &terminal, 1000, 20), None);
    }
}
