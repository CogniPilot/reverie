use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::OwnedFd,
    process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal},
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

pub struct SubagentProcess {
    pid: u32,
    directory: PathBuf,
    child: OwnedFd,
    sessions: Vec<String>,
    parent: Option<String>,
}

impl SubagentProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn matches(&self, session: &str) -> bool {
        self.sessions.iter().any(|id| id == session)
    }

    pub fn selected_for_stop(&self, session: &str) -> bool {
        self.parent.as_deref() == Some(session)
    }

    /// Recheck the same Claude process and session before signalling the retained descriptor.
    pub fn terminate(&self, session: &str) -> bool {
        self.selected_for_stop(session)
            && Evidence::read(&self.directory)
                .is_some_and(|evidence| evidence.bound_for_stop(session))
            && self.running()
            && pidfd_send_signal(&self.child, Signal::TERM).is_ok()
    }

    /// Signal delivery alone cannot confirm process exit. Only the original
    /// descriptor becoming readable during this bounded wait can do so.
    pub fn confirm_exit(&self, deadline: Instant) -> bool {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let Ok(seconds) = i64::try_from(remaining.as_secs()) else {
            return false;
        };
        self.exited_within(Timespec {
            tv_sec: seconds,
            tv_nsec: remaining.subsec_nanos().into(),
        })
    }

    fn exited_within(&self, timeout: Timespec) -> bool {
        let mut fd = [PollFd::new(&self.child, PollFlags::IN)];
        poll(&mut fd, Some(&timeout)).is_ok_and(|ready| ready == 1)
            && fd[0].revents().contains(PollFlags::IN)
    }

    fn running(&self) -> bool {
        let mut fd = [PollFd::new(&self.child, PollFlags::IN)];
        poll(&mut fd, Some(&Timespec::default())).is_ok_and(|ready| ready == 0)
    }
}

pub fn scan(sessions: &[String]) -> std::io::Result<Vec<SubagentProcess>> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc")? {
        if let Some(process) = observe(entry?.path(), sessions) {
            found.push(process);
        }
    }
    found.sort_unstable_by_key(SubagentProcess::pid);
    Ok(found)
}

fn observe(directory: PathBuf, sessions: &[String]) -> Option<SubagentProcess> {
    let pid: i32 = directory.file_name()?.to_str()?.parse().ok()?;
    let command = fs::read(directory.join("cmdline")).ok()?;
    if !claude(&command) {
        return None;
    }
    let child = pidfd_open(Pid::from_raw(pid)?, PidfdFlags::empty()).ok()?;
    let evidence = Evidence::read(&directory)?;
    let matched: Vec<_> = sessions
        .iter()
        .filter(|session| evidence.matches(session))
        .cloned()
        .collect();
    let observation = SubagentProcess {
        pid: pid.try_into().ok()?,
        directory,
        child,
        parent: matched
            .iter()
            .find(|session| evidence.bound_for_stop(session))
            .cloned(),
        sessions: matched,
    };
    (!observation.sessions.is_empty() && observation.running()).then_some(observation)
}

struct Evidence {
    command: Vec<u8>,
    environment: Vec<u8>,
}

impl Evidence {
    fn read(directory: &Path) -> Option<Self> {
        let command = fs::read(directory.join("cmdline")).ok()?;
        let environment = fs::read(directory.join("environ")).ok()?;
        let managed = fields(&environment).any(|variable| variable == b"REVERIE_MUX=1");
        (claude(&command) && !managed).then_some(Self {
            command,
            environment,
        })
    }

    fn matches(&self, session: &str) -> bool {
        let id = session.as_bytes();
        !id.is_empty()
            && (fields(&self.environment).any(|variable| after_equals(variable) == Some(id))
                || fields(&self.command).skip(1).any(|argument| {
                    argument == id || argument.strip_prefix(b"--session-id=") == Some(id)
                }))
    }

    /// A matching argument or an unrelated environment value can keep a
    /// transcript under observation. Neither proves a parent relationship.
    fn bound_for_stop(&self, session: &str) -> bool {
        let mut parents = fields(&self.environment).filter_map(parent_binding);
        !session.is_empty()
            && parents.next() == Some(session.as_bytes())
            && parents.all(|value| value == session.as_bytes())
    }
}

/// A bare key is an invalid binding. Give it the same veto as an empty value.
fn parent_binding(field: &[u8]) -> Option<&[u8]> {
    let mut parts = field.splitn(2, |byte| *byte == b'=');
    match parts.next()? {
        b"PARENT" | b"REVERIE_SESSION_ID" => Some(parts.next().unwrap_or_default()),
        _ => None,
    }
}

fn fields(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|byte| *byte == 0)
}

fn after_equals(field: &[u8]) -> Option<&[u8]> {
    field
        .iter()
        .position(|byte| *byte == b'=')
        .map(|index| &field[index + 1..])
}

fn basename(path: &[u8]) -> &[u8] {
    path.rsplit(|byte| *byte == b'/').next().unwrap_or_default()
}

fn claude(command: &[u8]) -> bool {
    let mut arguments = fields(command);
    match arguments.next().map(basename) {
        Some(b"claude") => true,
        Some(b"node" | b"nodejs") => arguments
            .next()
            .is_some_and(|script| script.ends_with(b"/@anthropic-ai/claude-code/cli.js")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::process::{CommandExt, ExitStatusExt},
        process::{Child, Command, Stdio},
    };

    fn fixture(session: &str, managed: bool) -> Child {
        Command::new("bash")
            .arg0("claude")
            .args(["--noprofile", "--norc", "-c", "read -r -t 3"])
            .stdin(Stdio::piped())
            .env_remove("BASH_ENV")
            .env_remove("REVERIE_SESSION_ID")
            .env("REVERIE_MUX", if managed { "1" } else { "0" })
            .env("PARENT", session)
            .spawn()
            .unwrap()
    }

    #[test]
    fn claude_scan_requires_an_exact_binding_on_the_provider_command() {
        assert!(claude(b"/opt/bin/claude\0--session-id=session-1\0"));
        assert!(claude(
            b"/opt/bin/node\0/opt/node_modules/@anthropic-ai/claude-code/cli.js\0"
        ));
        assert!(!claude(b"/bin/grep\0claude\0session-1\0"));
        let evidence = Evidence {
            command: b"claude\0--session-id=session-1\0".to_vec(),
            environment: b"PARENT=session-2\0".to_vec(),
        };
        assert!(evidence.matches("session-1"));
        assert!(evidence.matches("session-2"));
        assert!(!evidence.matches("session"));
        assert!(!evidence.matches(""));
        assert!(evidence.bound_for_stop("session-2"));
        assert!(!evidence.bound_for_stop("session-1"));
    }

    #[test]
    fn incidental_matches_and_conflicting_parent_bindings_cannot_signal_an_external_session() {
        for environment in [
            &b"UNRELATED=target\0"[..],
            b"PARENT=target\0REVERIE_SESSION_ID=other\0",
            b"PARENT=other\0PARENT=target\0",
            b"PARENT=target\0REVERIE_SESSION_ID=\0",
            b"PARENT=target\0REVERIE_SESSION_ID\0",
            b"PARENT\0REVERIE_SESSION_ID=target\0",
            b"NOT_PARENT=target\0",
            b"",
        ] {
            let evidence = Evidence {
                command: b"claude\0--session-id=target\0".to_vec(),
                environment: environment.to_vec(),
            };
            assert!(evidence.matches("target"));
            assert!(!evidence.bound_for_stop("target"));
        }
    }

    #[test]
    fn stop_requires_a_nonempty_parent_and_all_bindings_must_agree() {
        for environment in [
            &b"REVERIE_SESSION_ID=target\0"[..],
            b"OTHER=value\0PARENT=target\0REVERIE_SESSION_ID=target\0",
        ] {
            let evidence = Evidence {
                command: b"claude\0".to_vec(),
                environment: environment.to_vec(),
            };
            assert!(evidence.bound_for_stop("target"));
            assert!(!evidence.bound_for_stop(""));
        }
        let empty = Evidence {
            command: b"claude\0".to_vec(),
            environment: b"REVERIE_SESSION_ID=\0".to_vec(),
        };
        assert!(!empty.bound_for_stop(""));
    }

    #[test]
    fn term_is_sent_to_the_observed_child_and_only_for_its_session() {
        let session = format!("subagent-process-test-{}", std::process::id());
        let mut child = fixture(&session, false);
        let mut managed = fixture(&session, true);
        let processes = scan(std::slice::from_ref(&session)).unwrap();
        let observation = processes
            .iter()
            .find(|process| process.pid() == child.id())
            .unwrap();

        assert!(
            processes
                .iter()
                .all(|process| process.pid() != managed.id())
        );
        assert!(!observation.terminate("another-session"));
        assert!(!observation.exited_within(Timespec::default()));
        assert!(observation.terminate(&session));
        assert!(observation.confirm_exit(Instant::now() + std::time::Duration::from_secs(1)));
        assert_eq!(child.wait().unwrap().signal(), Some(Signal::TERM.as_raw()));
        assert!(!observation.terminate(&session));
        assert!(managed.try_wait().unwrap().is_none());
        managed.kill().unwrap();
        managed.wait().unwrap();
    }
}
