use super::*;
mod create;
mod end;
mod parts;
mod respawn_environment;
use reverie_contracts::terminal_lane_v1::Part;
use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const NAME: &str = "reverie-0a1b2c3d";

/// A private tmux server, ended with the test.
struct Socket(String);

impl Socket {
    fn new() -> Option<Self> {
        Command::new("tmux").arg("-V").output().ok()?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(Self(format!(
            "reverie-effects-test-{}-{nanos:x}",
            std::process::id()
        )))
    }

    fn tmux(&self, args: &[&str]) -> String {
        let output = Command::new("tmux")
            .args(["-L", &self.0, "-f", "/dev/null"])
            .args(args)
            .stderr(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.tmux(&["kill-server"]);
    }
}

fn environment() -> BTreeMap<String, String> {
    ["PATH", "HOME"]
        .into_iter()
        .filter_map(|key| Some((key.to_owned(), std::env::var(key).ok()?)))
        .collect()
}

fn name() -> String {
    NAME.into()
}

async fn screen(installed: &Installed, socket: &str, wanted: &str) -> String {
    let mut text = String::new();
    for _ in 0..50 {
        let capture = Effect::Capture {
            name: name(),
            pane: None,
            escapes: false,
        };
        if let Outcome::Text(Some(Part { part, .. })) = installed.carry_out(socket, capture).await {
            text = part;
            if text.contains(wanted) {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    text
}

async fn pane_pid(installed: &Installed, socket: &str) -> i32 {
    match installed
        .carry_out(socket, Effect::PanePid { name: name() })
        .await
    {
        Outcome::Pid(Some(pid)) => pid,
        outcome => panic!("no pane pid: {outcome:?}"),
    }
}

#[tokio::test]
async fn claimed_respawn_observes_and_publishes_the_replacement_once() {
    use crate::office_terminals::mux::{Mux, OfficeMux};
    use reverie_contracts::terminal_lane_v1::{Document, Read, Reply, RespawnMode, SessionId};

    let Some(server) = Socket::new() else {
        return;
    };
    let socket = server.0.as_str();
    let installed = Installed::default();
    server.tmux(&["new-session", "-d", "-s", NAME, "exec sleep 30"]);
    let original_pid = pane_pid(&installed, socket).await;
    let original_pane = server.tmux(&["display-message", "-p", "-t", NAME, "#{pane_id}"]);
    let state = crate::test_process::fixture_directory("reverie-respawn");
    let saved = state.join("mux-sessions.json");
    let mux = Mux::restore(&saved, OfficeMux::named(server.0.clone()), || {}).unwrap();
    let row = Document::parse(format!(
        r#"{{"sessionId":"fixture","muxName":"{NAME}","pid":{original_pid},"mode":"claude","owner":"original"}}"#
    ))
    .unwrap();
    let Some(Ok(Reply::MuxRegistered { registration })) = mux.read(Read::MuxRegister { row })
    else {
        panic!("fixture registration refused");
    };
    let Some(Ok(Reply::MuxBegun { mutation })) = mux.read(Read::MuxBegin {
        session_id: SessionId::parse("fixture").unwrap(),
    }) else {
        panic!("fixture mutation refused");
    };
    let restart = |mode, owner: Option<&str>, selected| {
        Effect::Respawn(Respawn {
            mutation: mutation.clone(),
            registration: selected,
            owner: owner.map(str::to_owned),
            program: Text::Inline(r#"printf '%s\n' 'native; $opaque'; exec sleep 30"#.into()),
            mode,
            boxed: false,
            environment: environment(),
        })
    };
    let owner = Some("original");
    for denied in [None, Some("other")] {
        let wrong = restart(RespawnMode::Force, denied, registration.clone());
        assert_eq!(mux.tmux(wrong).await, Err(Refusal::REPLACED));
    }
    let mut foreign = registration.clone();
    foreign.session_id = SessionId::parse("another").unwrap();
    assert_eq!(
        mux.tmux(restart(RespawnMode::Force, owner, foreign)).await,
        Err(Refusal::REPLACED)
    );
    for mode in [RespawnMode::DeadOnly, RespawnMode::WorkerViewer] {
        assert_eq!(
            mux.tmux(restart(mode, owner, registration.clone())).await,
            Ok(Outcome::Respawned(None))
        );
    }
    let force = || restart(RespawnMode::Force, owner, registration.clone());
    assert_eq!(pane_pid(&installed, socket).await, original_pid);
    let Ok(Outcome::Respawned(Some(replacement))) = mux.tmux(force()).await else {
        panic!("the original claim did not publish its replacement");
    };
    let new_pid = pane_pid(&installed, socket).await;
    assert_ne!(new_pid, original_pid);
    assert_eq!(replacement.pid.get(), new_pid);
    assert_eq!(
        server.tmux(&["display-message", "-p", "-t", NAME, "#{pane_id}"]),
        original_pane
    );
    assert!(
        screen(&installed, socket, "native; $opaque")
            .await
            .contains("native; $opaque")
    );
    assert_eq!(mux.tmux(force()).await, Err(Refusal::REPLACED));
    assert_eq!(
        mux.read(Read::MuxRemove { registration }),
        Some(Err(Refusal::REPLACED))
    );
    assert_eq!(
        mux.flush().await,
        reverie_contracts::terminal_lane_v1::Flushed::Saved
    );
    let bytes = std::fs::read_to_string(saved).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&bytes).unwrap()[0]["pid"],
        new_pid
    );
    drop(mux);
    std::fs::remove_dir_all(state).unwrap();
}

#[tokio::test]
async fn activity_and_sign_in_evidence_require_the_active_registered_pane() {
    use crate::office_terminals::mux::{Mux, OfficeMux};
    use reverie_contracts::terminal_lane_v1::{Document, Read, Reply};

    let Some(server) = Socket::new() else {
        return;
    };
    let socket = server.0.as_str();
    let installed = Installed::default();
    server.tmux(&[
        "new-session",
        "-d",
        "-s",
        NAME,
        "printf '\\033[31mPaste code here if prompted\\033[0m\\n'; exec cat",
    ]);
    assert!(
        screen(&installed, socket, "Paste code here if prompted")
            .await
            .contains("Paste code here if prompted")
    );
    let pid = pane_pid(&installed, socket).await;
    let state = std::env::temp_dir().join(socket);
    std::fs::create_dir(&state).unwrap();
    let saved = state.join("mux-sessions.json");
    let mux = Mux::restore(&saved, OfficeMux::named(server.0.clone()), Box::new(|| {})).unwrap();
    let row = Document::parse(format!(
        r#"{{"sessionId":"fixture","muxName":"{NAME}","pid":{pid}}}"#
    ))
    .unwrap();
    let Some(Ok(Reply::MuxRegistered { registration })) = mux.read(Read::MuxRegister { row })
    else {
        panic!("fixture registration refused");
    };
    let observe = || Effect::SignIn {
        name: name(),
        registration: registration.clone(),
    };
    assert_eq!(
        mux.tmux(observe()).await,
        Ok(Outcome::SignedOut(Some(true)))
    );
    let activity = |escapes| Effect::ActivityScreen {
        name: name(),
        registration: registration.clone(),
        escapes,
    };
    for escapes in [false, true] {
        let Ok(Outcome::Text(Some(frame))) = mux.tmux(activity(escapes)).await else {
            panic!("registered activity frame unavailable");
        };
        assert!(frame.part.contains("Paste code here if prompted"));
        assert_eq!(frame.part.contains('\u{1b}'), escapes);
    }
    assert_eq!(
        mux.read(Read::MuxRemove {
            registration: registration.clone()
        }),
        Some(Ok(Reply::MuxDone))
    );
    assert_eq!(mux.tmux(observe()).await, Err(Refusal::REPLACED));
    assert_eq!(mux.tmux(activity(false)).await, Err(Refusal::REPLACED));
    let _ = mux.flush().await;
    drop(mux);
    std::fs::remove_dir_all(state).unwrap();
}

#[tokio::test]
async fn newline_writes_exact_bytes_only_to_the_active_registered_pane() {
    use crate::office_terminals::mux::{Mux, OfficeMux};
    use reverie_contracts::terminal_lane_v1::{Document, Newline, Read, Reply};

    let Some(server) = Socket::new() else {
        return;
    };
    let socket = server.0.as_str();
    let installed = Installed::default();
    server.tmux(&[
        "new-session",
        "-d",
        "-s",
        NAME,
        "stty raw -echo; printf 'reading'; dd bs=1 count=3 status=none | od -t x1 -An; exec cat",
    ]);
    assert!(
        screen(&installed, socket, "reading")
            .await
            .contains("reading")
    );
    let pid = pane_pid(&installed, socket).await;
    let state = std::env::temp_dir().join(socket);
    std::fs::create_dir(&state).unwrap();
    let mux = Mux::restore(
        &state.join("mux-sessions.json"),
        OfficeMux::named(server.0.clone()),
        Box::new(|| {}),
    )
    .unwrap();
    let row = Document::parse(format!(
        r#"{{"sessionId":"fixture","muxName":"{NAME}","pid":{pid}}}"#
    ))
    .unwrap();
    let Some(Ok(Reply::MuxRegistered { registration })) = mux.read(Read::MuxRegister { row })
    else {
        panic!("fixture registration refused");
    };
    let newline = |chord| Effect::Newline {
        name: name(),
        registration: registration.clone(),
        chord,
    };
    for chord in [Newline::LineFeed, Newline::EscEnter] {
        assert_eq!(
            mux.tmux(newline(chord)).await,
            Ok(Outcome::Effected(Effected::Applied))
        );
    }
    assert!(
        screen(&installed, socket, "0a 1b 0d")
            .await
            .contains("0a 1b 0d"),
        "the input chord must reach the application byte-for-byte"
    );
    assert_eq!(
        mux.read(Read::MuxRemove {
            registration: registration.clone()
        }),
        Some(Ok(Reply::MuxDone))
    );
    assert_eq!(
        mux.tmux(newline(Newline::LineFeed)).await,
        Ok(Outcome::Effected(Effected::Refused))
    );
    let _ = mux.flush().await;
    drop(mux);
    std::fs::remove_dir_all(state).unwrap();
}

/// The owner's effects on a real private tmux server: environment changes,
/// keys only into the pane they name, capture and removal.
#[tokio::test]
async fn effects_reach_only_the_named_office_pane_on_a_real_socket() {
    let Some(server) = Socket::new() else {
        return;
    };
    let socket = server.0.as_str();
    let installed = Installed::default();
    server.tmux(&["new-session", "-d", "-s", NAME, "exec cat"]);
    let exists = installed
        .carry_out(socket, Effect::Exists { name: name() })
        .await;
    assert_eq!(exists, Outcome::Done(true));

    let value = "a value' with $(words) and ;";
    let set = Effect::SetEnvironment {
        name: name(),
        key: "REVERIE_EFFECT_TEST".into(),
        value: Some(Text::Inline(value.into())),
        mutation: None,
    };
    assert_eq!(installed.carry_out(socket, set).await, Outcome::Done(true));
    let shown = server.tmux(&["show-environment", "-t", NAME, "REVERIE_EFFECT_TEST"]);
    assert_eq!(shown.trim_end(), format!("REVERIE_EFFECT_TEST={value}"));

    let pid = pane_pid(&installed, socket).await;
    let keys = |pid, text: &str| Effect::Input {
        name: name(),
        pid,
        keys: Keys::Literal {
            text: Text::Inline(text.into()),
        },
    };
    let refused = installed
        .carry_out(socket, keys(pid + 100_000, "elsewhere"))
        .await;
    assert_eq!(refused, Outcome::Effected(Effected::Refused));
    let typed = installed.carry_out(socket, keys(pid, "typed")).await;
    assert_eq!(typed, Outcome::Effected(Effected::Applied));
    let seen = screen(&installed, socket, "typed").await;
    assert!(
        seen.contains("typed") && !seen.contains("elsewhere"),
        "{seen}"
    );

    for effect in [
        Effect::HideStatus { name: name() },
        Effect::Mouse {
            name: name(),
            on: true,
        },
    ] {
        assert_eq!(
            installed.carry_out(socket, effect).await,
            Outcome::Done(true)
        );
    }
    let mouse = server.tmux(&["show-options", "-v", "-t", NAME, "mouse"]);
    assert_eq!(mouse.trim_end(), "on");

    // Only Office names are effects: another session is never named, even by prefix.
    let other = Effect::Kill {
        name: "reverie-0a1b".into(),
    };
    assert_eq!(
        installed.carry_out(socket, other).await,
        Outcome::Done(false)
    );
    let kill = Effect::Kill { name: name() };
    assert_eq!(installed.carry_out(socket, kill).await, Outcome::Done(true));
    let gone = installed
        .carry_out(socket, Effect::Exists { name: name() })
        .await;
    assert_eq!(gone, Outcome::Done(false));
}

#[test]
fn a_held_text_is_bounded_and_pushes_out_the_oldest() {
    let held = HeldTexts::default();
    let mut ids = Vec::new();
    for _ in 0..=MAX_HELD {
        let Ok(Outcome::Held(id)) = held.hold("part".into(), None) else {
            panic!("a part is held");
        };
        ids.push(id);
    }
    // The first is gone, the last is kept.
    assert_eq!(held.take(ids[0]), Err(Refusal::INVALID));
    assert_eq!(
        held.take(ids[MAX_HELD]),
        Ok(Outcome::Text(Some(Part {
            part: "part".into(),
            rest: None
        })))
    );
    // A part added to a text no longer held is refused rather than started anew.
    assert_eq!(
        held.hold("more".into(), Some(ids[0])),
        Err(Refusal::INVALID)
    );
}

#[tokio::test]
async fn local_hook_publication_uses_the_observed_tmux_generation_and_saved_binding() {
    use crate::office_terminals::mux::{Mux, OfficeMux, SAVED_FILE};
    use reverie_contracts::terminal_lane_v1::{Document, Flushed, Read, Reply};
    use reverie_store::mux_metadata::SavedMuxSessions;

    let Some(server) = Socket::new() else {
        return;
    };
    server.tmux(&["new-session", "-d", "-s", NAME, "exec sleep 30"]);
    server.tmux(&[
        "set-environment",
        "-t",
        NAME,
        "REVERIE_HOOK_GENERATION",
        "fixture-generation",
    ]);
    let pid = pane_pid(&Installed::default(), &server.0).await;
    let state = crate::test_process::fixture_directory("reverie-local-hooks");
    let mux = Mux::restore(
        &state.join(SAVED_FILE),
        OfficeMux::named(server.0.clone()),
        || {},
    )
    .unwrap();
    let row = Document::parse(format!(
        r#"{{"sessionId":"fixture","muxName":"{NAME}","pid":{pid},"mode":"claude"}}"#
    ))
    .unwrap();
    let Some(Ok(Reply::MuxRegistered { registration })) = mux.read(Read::MuxRegister { row })
    else {
        panic!("fixture registration refused");
    };
    let observe = |generation: &str| Effect::ObserveLocalHooks {
        registration: registration.clone(),
        generation: generation.into(),
    };
    assert_eq!(
        mux.tmux(observe("different")).await,
        Ok(Outcome::LocalHookObservation(None))
    );
    let Ok(Outcome::LocalHookObservation(Some(ticket))) =
        mux.tmux(observe("fixture-generation")).await
    else {
        panic!("expected observation of the exact live pane");
    };
    assert_eq!(
        mux.tmux_blocking(Effect::PublishLocalHooks {
            registration: registration.clone(),
            ticket
        }),
        Ok(Outcome::Done(true))
    );
    assert_eq!(mux.flush().await, Flushed::Saved);
    let (saved, binding) = SavedMuxSessions::read_provider_hooks(&state, "fixture")
        .unwrap()
        .unwrap();
    let witness = tmux_observation::observe_provider_hooks(&server.0, NAME, pid)
        .await
        .unwrap();
    assert_eq!(saved.pid, pid);
    assert_eq!(&binding, witness.binding());
    assert_eq!(
        mux.tmux_blocking(Effect::ClearLocalHooks { registration }),
        Ok(Outcome::Done(true))
    );
    assert_eq!(mux.flush().await, Flushed::Saved);
    assert!(
        SavedMuxSessions::read_provider_hooks(&state, "fixture")
            .unwrap()
            .is_none()
    );
    drop(mux);
    std::fs::remove_dir_all(state).unwrap();
}
