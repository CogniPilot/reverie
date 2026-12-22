use super::*;
use crate::provider_view::Selection;
use std::{path::PathBuf, process::Command};

fn original() -> Pane {
    Pane {
        selection: Selection {
            pane: "%0".into(),
            pid: 21,
            hooks: None,
        },
        start: 40,
    }
}

fn fresh(pane: &Pane) -> Fresh<'_> {
    Fresh {
        pane,
        attempt: NativeOperationId::from_random_bytes([7; 16]),
        generation: NativeOperationId::from_random_bytes([8; 16]),
    }
}

fn settings(fresh: &Fresh<'_>) -> Settings {
    Settings {
        stop: Some(format!("{}:21:40:22:41:21:34816", fresh.attempt.as_str())),
        start: Some(fresh.marker()),
        remain: Some("on".to_owned()),
        receipt: None,
        hook: format!("pane-died[0] {KEEP_HOOK}\n"),
    }
}

#[test]
fn readiness_allows_a_previous_release_receipt_and_refuses_unowned_settings() {
    let original = original();
    let fresh = fresh(&original);
    let mut state = Settings {
        stop: None,
        start: None,
        remain: None,
        receipt: None,
        hook: String::new(),
    };
    state.check_unarmed().unwrap();
    state.receipt = Some(format!("{}:31:50", fresh.marker()));
    state.check_unarmed().unwrap();
    state.start = Some(String::new());
    assert!(state.check_unarmed().is_err());
    state.start = None;
    state.hook = format!("pane-died[0] {KEEP_HOOK}\n");
    assert!(state.check_unarmed().is_err());
    state.hook.clear();
    state.receipt = Some("malformed".to_owned());
    assert!(state.check_unarmed().is_err());
}

#[test]
fn only_the_exact_receipt_allows_partial_cleanup_on_reopen() {
    let original = original();
    let fresh = fresh(&original);
    let receipt = format!("{}:31:50", fresh.marker());
    let mut state = settings(&fresh);
    state.check_owned(&fresh, &receipt).unwrap();
    state.hook.clear();
    state.stop = None;
    assert!(state.check_owned(&fresh, &receipt).is_err());
    state.receipt = Some(format!("{}:32:50", fresh.marker()));
    assert!(state.check_owned(&fresh, &receipt).is_err());
    state.receipt = Some(receipt.clone());
    state.check_owned(&fresh, &receipt).unwrap();
    assert!(!state.clean(&receipt));
    state.start = None;
    state.remain = None;
    assert!(state.clean(&receipt));

    state.hook = "pane-died[0] display-message -p other-owner\n".to_owned();
    assert!(state.check_owned(&fresh, &receipt).is_err());
    state.hook.clear();
    state.remain = Some("failed".to_owned());
    assert!(state.check_owned(&fresh, &receipt).is_err());
    state.remain = None;
    state.stop = Some("different-stop".to_owned());
    assert!(state.check_owned(&fresh, &receipt).is_err());
}

struct Server(PathBuf);

impl Server {
    fn command(&self) -> Command {
        let mut command = Command::new("tmux");
        command.arg("-S").arg(&self.0).args(["-f", "/dev/null"]);
        command
    }

    fn call(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn apply(&self, snapshot: &Snapshot, receipt: &str) -> String {
        self.call(&[
            "if-shell",
            "-F",
            "-t",
            &snapshot.target[3],
            &snapshot.condition(),
            &snapshot.commands(receipt).unwrap(),
        ])
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.command().arg("kill-server").output();
    }
}

#[test]
fn tmux_preserves_inherited_settings_and_guards_against_a_changed_local_hook() {
    if Command::new("tmux").arg("-V").output().is_err() {
        return;
    }
    let server =
        Server(std::env::temp_dir().join(format!("rv-release-{}.sock", std::process::id())));
    server.call(&["new-session", "-d", "-s", "recovery", "sleep 60"]);
    let format = TARGET.map(|field| format!("#{{{field}}}")).join("|");
    let target = server.call(&["display-message", "-p", "-t", "recovery", &format]);
    let target: [String; TARGET.len()] = target
        .trim_end()
        .split('|')
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let original = original();
    let fresh = fresh(&original);
    let snapshot = Snapshot {
        target,
        settings: settings(&fresh),
    };
    let pane = &snapshot.target[3];
    let session = &snapshot.target[1];
    let receipt = format!("{}:50:80", fresh.marker());
    server.call(&[
        "set-hook",
        "-g",
        "pane-died",
        "display-message -p ordinary-exit",
    ]);
    server.call(&["set-option", "-gw", "remain-on-exit", "failed"]);
    server.call(&["set-hook", "-t", session, "pane-died", KEEP_HOOK]);
    for (option, value) in snapshot.settings.options() {
        server.call(&["set-option", "-p", "-t", pane, option, value.unwrap()]);
    }
    server.call(&[
        "set-hook",
        "-t",
        session,
        "pane-died[4]",
        "display-message -p foreign-hook",
    ]);
    assert_eq!(server.apply(&snapshot, &receipt), "");
    assert_eq!(
        server.call(&["show-options", "-pqv", "-t", pane, RECEIPT]),
        ""
    );
    let hooks = server.call(&["show-hooks", "-t", session, "pane-died"]);
    assert!(hooks.contains("foreign-hook"));

    server.call(&["set-hook", "-u", "-t", session, "pane-died[4]"]);
    assert_eq!(server.apply(&snapshot, &receipt), format!("{APPLIED}\n"));
    assert_eq!(
        server.call(&["show-options", "-pqv", "-t", pane, RECEIPT]),
        format!("{receipt}\n")
    );
    for (option, _) in snapshot.settings.options() {
        assert_eq!(
            server.call(&["show-options", "-pqv", "-t", pane, option]),
            ""
        );
    }
    assert_eq!(server.call(&["show-hooks", "-t", session, "pane-died"]), "");
    assert_eq!(
        server.call(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{remain-on-exit}|#{pane-died}"
        ]),
        "failed|display-message -p ordinary-exit\n"
    );
}
