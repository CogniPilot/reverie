use super::*;
use crate::provider_view::Selection;
use std::{
    os::unix::process::ExitStatusExt,
    process::{Child, Command},
};

#[test]
fn marker_binds_attempt_old_pane_and_provider_terminal() {
    let pane = Pane {
        selection: Selection {
            pane: "%2".into(),
            pid: 20,
            hooks: None,
        },
        start: 40,
    };
    let attempt = NativeOperationId::from_random_bytes([8; 16]);
    let retention = Retention::new(&attempt, &pane);
    let original = ClaudeProcesses {
        launcher: Some(ProcessIdentity { pid: 20, birth: 40 }),
        provider: ProcessIdentity { pid: 30, birth: 44 },
        terminal: TerminalIdentity {
            session: 20,
            tty: 34816,
        },
    };
    let marker = retention.marker(original);
    assert_eq!(
        retention.marker_provider(&marker).unwrap(),
        (original.provider, original.terminal)
    );
    for invalid in [
        marker.replace(":20:40:", ":20:41:"),
        marker.replace(":30:44:", ":20:44:"),
        marker.replace(":34816", ":0"),
    ] {
        assert!(retention.marker_provider(&invalid).is_err());
    }
    let different_attempt = NativeOperationId::from_random_bytes([9; 16]);
    assert!(
        Retention::new(&different_attempt, &pane)
            .marker_provider(&marker)
            .is_err()
    );
}

struct Sleeper(Child);

impl Sleeper {
    fn start() -> Self {
        Self(Command::new("sleep").arg("30").spawn().unwrap())
    }

    fn handle(&self) -> OwnedFd {
        let pid = Pid::from_raw(i32::try_from(self.0.id()).unwrap()).unwrap();
        pidfd_open(pid, PidfdFlags::empty()).unwrap()
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_stop_signals_only_the_pinned_launcher_and_provider() {
    let mut launcher = Sleeper::start();
    let mut provider = Sleeper::start();
    let mut neighbor = Sleeper::start();
    let pinned = OriginalClaude {
        launcher: Some(launcher.handle()),
        provider: provider.handle(),
    };
    pinned.terminate().unwrap();
    assert_eq!(
        launcher.0.wait().unwrap().signal(),
        Some(nix::libc::SIGKILL)
    );
    assert_eq!(
        provider.0.wait().unwrap().signal(),
        Some(nix::libc::SIGTERM)
    );
    assert!(neighbor.0.try_wait().unwrap().is_none());
}
