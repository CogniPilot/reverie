use super::{Installed, NAME, Socket, name, pane_pid};
use crate::office_terminals::mux::{Mux, OfficeMux};
use reverie_contracts::terminal_lane_v1::{
    Document, Effect, Outcome, Read, Reply, SessionId, Text,
};

#[tokio::test]
async fn respawn_environment_changes_only_the_original_pane() {
    let Some(server) = Socket::new() else {
        return;
    };
    server.tmux(&["new-session", "-d", "-s", "keep", "exec sleep 30"]);
    server.tmux(&["new-session", "-d", "-s", NAME, "exec sleep 30"]);
    let original = pane_pid(&Installed::default(), &server.0).await;
    let state = crate::test_process::fixture_directory("reverie-respawn-environment");
    let mux = Mux::restore(
        &state.join("mux-sessions.json"),
        OfficeMux::named(server.0.clone()),
        || {},
    )
    .unwrap();
    let row = Document::parse(format!(
        r#"{{"sessionId":"fixture","muxName":"{NAME}","pid":{original},"mode":"shell"}}"#
    ))
    .unwrap();
    assert!(matches!(
        mux.read(Read::MuxRegister { row }),
        Some(Ok(Reply::MuxRegistered { .. }))
    ));
    let Some(Ok(Reply::MuxBegun { mutation })) = mux.read(Read::MuxBegin {
        session_id: SessionId::parse("fixture").unwrap(),
    }) else {
        panic!("fixture mutation refused");
    };
    let key = "REVERIE_RESPAWN_TEST";
    let edit = |value: Option<&str>| Effect::SetEnvironment {
        name: name(),
        key: key.into(),
        value: value.map(|value| Text::Inline(value.into())),
        mutation: Some(mutation.clone()),
    };
    let environment = || server.tmux(&["show-environment", "-t", NAME]);
    assert_eq!(
        mux.tmux(edit(Some("original literal $value;"))).await,
        Ok(Outcome::Done(true))
    );
    assert!(environment().contains("REVERIE_RESPAWN_TEST=original literal $value;"));
    assert_eq!(mux.tmux(edit(None)).await, Ok(Outcome::Done(true)));
    assert!(!environment().contains("REVERIE_RESPAWN_TEST="));

    server.tmux(&["kill-session", "-t", NAME]);
    server.tmux(&["new-session", "-d", "-s", NAME, "exec sleep 30"]);
    assert_ne!(pane_pid(&Installed::default(), &server.0).await, original);
    assert_eq!(
        mux.tmux(edit(Some("must stay private"))).await,
        Ok(Outcome::Done(false))
    );
    assert!(!environment().contains("REVERIE_RESPAWN_TEST="));
    drop(mux);
    std::fs::remove_dir_all(state).unwrap();
}
