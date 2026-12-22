use super::*;
use reverie_contracts::terminal_lane_v1::Part;
use std::{
    collections::BTreeMap,
    num::NonZeroU64,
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

/// The owner's effects on a real private tmux server: the session, its environment, a
/// launch, keys only into the pane they name, a capture and the kill.
#[tokio::test]
async fn effects_reach_only_the_named_office_pane_on_a_real_socket() {
    let Some(server) = Socket::new() else {
        return;
    };
    let socket = server.0.as_str();
    let installed = Installed::default();
    let create = Effect::Create {
        name: name(),
        history_limit: NonZeroU64::new(5_000).unwrap(),
        environment: environment(),
    };
    assert_eq!(
        installed.carry_out(socket, create).await,
        Outcome::Done(true)
    );
    let exists = installed
        .carry_out(socket, Effect::Exists { name: name() })
        .await;
    assert_eq!(exists, Outcome::Done(true));

    let value = "a value' with $(words) and ;";
    let set = Effect::SetEnvironment {
        name: name(),
        key: "REVERIE_EFFECT_TEST".into(),
        value: Some(Text::Inline(value.into())),
    };
    assert_eq!(installed.carry_out(socket, set).await, Outcome::Done(true));
    let shown = server.tmux(&["show-environment", "-t", NAME, "REVERIE_EFFECT_TEST"]);
    assert_eq!(shown.trim_end(), format!("REVERIE_EFFECT_TEST={value}"));

    let launch = Effect::Launch {
        name: name(),
        program: Text::Inline("printf 'launched\\n'; exec sleep 30".into()),
        only_if_dead: false,
        boxed: false,
        environment: environment(),
    };
    let launched = installed.carry_out(socket, launch).await;
    assert_eq!(launched, Outcome::Effected(Effected::Applied));
    assert!(
        screen(&installed, socket, "launched")
            .await
            .contains("launched")
    );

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
