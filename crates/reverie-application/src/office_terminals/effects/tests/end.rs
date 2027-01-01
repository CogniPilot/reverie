//! Exercise the registered session stop against a real private server.
use super::*;
use crate::office_terminals::mux::{Mux, OfficeMux};
use reverie_contracts::terminal_lane_v1::{Document, Read, Reply, SessionId};

#[derive(Clone, Copy, Debug)]
enum Switch {
    Unchanged,
    Respawn,
    Recreate,
    Absent,
}

async fn registered_stop(switch: Switch) {
    let Some(server) = Socket::new() else { return };
    let installed = Installed::default();
    let start = || server.tmux(&["new-session", "-d", "-s", NAME, "sleep", "60"]);
    start();
    let original = pane_pid(&installed, &server.0).await;
    let state = crate::test_process::fixture_directory("reverie-registered-end");
    let saved = state.join("mux-sessions.json");
    let mux = Mux::restore(&saved, OfficeMux::named(server.0.clone()), || {}).unwrap();
    let row = Document::parse(format!(
        r#"{{"sessionId":"fixture","muxName":"{NAME}","pid":{original},"mode":"shell"}}"#
    ))
    .unwrap();
    let Some(Ok(Reply::MuxRegistered { registration })) = mux.read(Read::MuxRegister { row })
    else {
        panic!("fixture registration refused")
    };
    match switch {
        Switch::Unchanged => {}
        Switch::Respawn => {
            server.tmux(&["respawn-pane", "-k", "-t", NAME, "sleep", "60"]);
        }
        Switch::Recreate | Switch::Absent => {
            server.tmux(&["new-session", "-d", "-s", "sentinel", "sleep", "60"]);
            server.tmux(&["kill-session", "-t", NAME]);
            if matches!(switch, Switch::Recreate) {
                start();
            }
        }
    }
    let id = SessionId::parse("fixture").unwrap();
    if matches!(switch, Switch::Respawn | Switch::Recreate) {
        let replacement = pane_pid(&installed, &server.0).await;
        assert_ne!(original, replacement);
        assert!(
            !mux.end(&id).await,
            "stop followed a new pane after {switch:?}"
        );
        assert_eq!(pane_pid(&installed, &server.0).await, replacement);
        let published = mux.published().unwrap();
        assert!(published.ended.is_empty());
        assert_eq!(published.sessions[0].registration, registration);
    } else {
        assert!(mux.end(&id).await);
        assert_eq!(mux.published().unwrap().ended, [registration]);
        assert!(!mux.end(&id).await);
    }
    mux.flush().await;
    drop(mux);
    std::fs::remove_dir_all(state).unwrap();
}

#[tokio::test]
async fn stop_rejects_a_new_process_in_the_same_pane() {
    registered_stop(Switch::Respawn).await;
}

#[tokio::test]
async fn stop_rejects_a_new_session_under_the_same_name() {
    registered_stop(Switch::Recreate).await;
}

#[tokio::test]
async fn stop_settles_the_original_or_confirmed_absence_only_once() {
    registered_stop(Switch::Unchanged).await;
    registered_stop(Switch::Absent).await;
}
