use super::{Socket, environment, name, pane_pid};
use crate::office_terminals::effects::Installed;
use crate::office_terminals::mux::{Mux, OfficeMux};
use reverie_contracts::terminal_lane_v1::{
    Effect, LaunchCreated, Mutation, Outcome, Read, Refusal, Reply, SessionId, Text,
};
use std::num::NonZeroU64;

const ID: &str = "0a1b2c3d-fixture";
const KEY: &str = "REVERIE_CREATION_TEST";

fn request(mux: &Mux, read: Read) -> Result<Reply, Refusal> {
    mux.read(read).unwrap()
}

fn fixture(socket: &Socket) -> (Mux, Mutation) {
    let dir = crate::test_process::fixture_directory("reverie-create");
    let mux = Mux::restore(
        &dir.join("mux-sessions.json"),
        OfficeMux::named(socket.0.clone()),
        || {},
    )
    .unwrap();
    let Reply::MuxBegun { mutation } = request(
        &mux,
        Read::MuxBegin {
            session_id: SessionId::parse(ID).unwrap(),
        },
    )
    .unwrap() else {
        panic!("expected creation claim");
    };
    (mux, mutation)
}

fn setup(mutation: &Mutation) -> Effect {
    Effect::CreateClaimed {
        mutation: mutation.clone(),
        history_limit: NonZeroU64::new(2000).unwrap(),
        environment: environment(),
    }
}

fn launch(mutation: &Mutation) -> Effect {
    Effect::LaunchCreated(LaunchCreated {
        mutation: mutation.clone(),
        program: Text::Inline("exec sleep 30".into()),
        boxed: false,
        environment: environment(),
        row: Text::Inline(format!(
            r#"{{"sessionId":"{ID}","muxName":"{}","pid":1,"createdAt":0,"mode":"shell","attached":false}}"#,
            name()
        )),
    })
}

fn publish(mutation: &Mutation) -> Read {
    Read::MuxCreatePublish {
        mutation: mutation.clone(),
    }
}

fn setenv(mutation: &Mutation, value: &str) -> Effect {
    Effect::SetEnvironment {
        name: name(),
        key: KEY.into(),
        value: Some(Text::Inline(value.into())),
        mutation: Some(mutation.clone()),
    }
}

#[tokio::test]
async fn publishes_the_observed_created_pane_once_after_separate_admission() {
    let Some(socket) = Socket::new() else {
        return;
    };
    let (mux, mutation) = fixture(&socket);
    assert_eq!(request(&mux, publish(&mutation)), Err(Refusal::REPLACED));
    assert_eq!(mux.tmux(setup(&mutation)).await, Ok(Outcome::Done(true)));
    assert_eq!(mux.tmux(setup(&mutation)).await, Err(Refusal::REPLACED));
    let installed = Installed::default();
    let placeholder = pane_pid(&installed, &socket.0).await;
    let value = "literal $PATH 'quoted' $(word);";
    assert_eq!(
        mux.tmux(setenv(&mutation, value)).await,
        Ok(Outcome::Done(true))
    );
    assert_eq!(
        socket
            .tmux(&["show-environment", "-t", &name(), KEY])
            .trim_end(),
        format!("{KEY}={value}")
    );
    assert_eq!(mux.tmux(launch(&mutation)).await, Ok(Outcome::Done(true)));
    assert!(mux.published().unwrap().sessions.is_empty());
    let pid = pane_pid(&installed, &socket.0).await;
    assert_ne!(pid, placeholder);
    let Reply::MuxRegistered { registration } = request(&mux, publish(&mutation)).unwrap() else {
        panic!("expected new registration");
    };
    assert_eq!(request(&mux, publish(&mutation)), Err(Refusal::REPLACED));
    assert_eq!(mux.tmux(launch(&mutation)).await, Err(Refusal::REPLACED));
    let published = mux.published().unwrap();
    assert_eq!(published.sessions[0].registration, registration);
    let row: serde_json::Value = serde_json::from_str(published.sessions[0].row.get()).unwrap();
    assert_eq!(row["pid"], pid);
    assert!(row["createdAt"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn a_reused_session_name_cannot_receive_setup_or_launch_from_an_old_claim() {
    let Some(socket) = Socket::new() else {
        return;
    };
    let (mux, mutation) = fixture(&socket);
    assert_eq!(mux.tmux(setup(&mutation)).await, Ok(Outcome::Done(true)));
    socket.tmux(&["new-session", "-d", "-s", "keep", "exec sleep 30"]);
    socket.tmux(&["kill-session", "-t", &name()]);
    socket.tmux(&["new-session", "-d", "-s", &name(), "exec sleep 30"]);
    let installed = Installed::default();
    let replacement = pane_pid(&installed, &socket.0).await;
    assert_eq!(
        mux.tmux(setenv(&mutation, "old")).await,
        Ok(Outcome::Done(false))
    );
    assert_eq!(mux.tmux(launch(&mutation)).await, Ok(Outcome::Done(false)));
    assert_eq!(request(&mux, publish(&mutation)), Err(Refusal::REPLACED));
    assert_eq!(pane_pid(&installed, &socket.0).await, replacement);
    assert!(mux.published().unwrap().sessions.is_empty());
}

#[tokio::test]
async fn release_discards_only_an_unlaunched_placeholder() {
    use reverie_host::tmux_observation::local_session_exists;
    use tokio::time::{Duration, sleep, timeout};

    let Some(socket) = Socket::new() else {
        return;
    };
    let (mux, unlaunched) = fixture(&socket);
    let release = |mutation: Mutation| request(&mux, Read::MuxRelease { mutation });
    assert_eq!(mux.tmux(setup(&unlaunched)).await, Ok(Outcome::Done(true)));
    assert_eq!(release(unlaunched), Ok(Reply::MuxDone));
    timeout(Duration::from_secs(5), async {
        while local_session_exists(&socket.0, &name()).await {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let Reply::MuxBegun { mutation: launched } = request(
        &mux,
        Read::MuxBegin {
            session_id: SessionId::parse(ID).unwrap(),
        },
    )
    .unwrap() else {
        panic!("expected a fresh creation claim");
    };
    assert_eq!(mux.tmux(setup(&launched)).await, Ok(Outcome::Done(true)));
    assert_eq!(mux.tmux(launch(&launched)).await, Ok(Outcome::Done(true)));
    assert_eq!(release(launched), Ok(Reply::MuxDone));
    assert!(local_session_exists(&socket.0, &name()).await);
    assert!(mux.published().unwrap().sessions.is_empty());
}
