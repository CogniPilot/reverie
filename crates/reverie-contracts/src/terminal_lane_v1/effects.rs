//! The tmux effects the console asks the owner to carry out on the Office socket.
//!
//! An effect names what to do and carries values, never a tmux command line: the owner
//! builds every command itself. A session name that is not an Office name, an environment
//! key the console never sets and a buffer name the console never makes are refused by the
//! owner's host and reported as not done, as the console's own checks reported them.
//!
//! A text longer than one frame crosses in parts. The console holds a long text with the
//! owner in [`Effect::Hold`] parts and names it by its [`Held`] id; the owner answers a long
//! text with its first part and the id of the rest, which the console takes with
//! [`Effect::Take`]. A held text is used once.
use super::{Mutation, PanePid, Registration};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, num::NonZeroU64};

/// The most UTF-8 bytes of text one part carries. Escaped as JSON, a part of control
/// characters is six times as long and still fits one frame with its envelope.
pub const MAX_PART: usize = 8 * 1024;

/// A text the owner holds between parts.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Held(pub u64);

/// A text an effect carries: inline when it fits one part, otherwise held with the owner.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Text {
    Inline(String),
    Held {
        #[serde(rename = "held")]
        held: Held,
    },
}

/// One key or paste of terminal input, as the console's input path issues it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Keys {
    /// Type this text as keys, never interpreted as key names.
    Literal {
        text: Text,
    },
    Enter,
    Escape,
    /// Load this text into the named paste buffer without touching the pane.
    Stage {
        text: Text,
        buffer: String,
    },
    /// Paste the named buffer as one bracketed paste and delete it.
    Paste {
        buffer: String,
    },
    /// Delete the named buffer.
    Discard {
        buffer: String,
    },
}

/// A composer newline, as selected by the CLI capabilities.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Newline {
    LineFeed,
    EscEnter,
}

/// How much of a pane a replay reads.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct History {
    pub lines: u32,
    pub max_bytes: u32,
    /// The scrollback and screen a remote pane reported, replayed in place of the local pane.
    pub scrollback: Option<Text>,
    pub screen: Option<Text>,
}

/// One effect on the Office tmux socket, or one question to it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Effect {
    /// Whether tmux can be run at all.
    Available,
    /// Whether the session exists.
    Exists {
        name: String,
    },
    /// The process id of the session's active pane.
    PanePid {
        name: String,
    },
    /// Whether the session's active pane holds a command that has exited.
    PaneDead {
        name: String,
    },
    /// Read the original session's active pane for startup planning.
    StartupPane {
        name: String,
    },
    /// The process id of the tmux server.
    ServerPid,
    /// Every pane of the socket as `pane_dead pane_pid session_name`.
    Liveness,
    /// Read the pane held by this exact Office registration.
    RegisteredLiveness {
        name: String,
        registration: Registration,
    },
    /// Read cached exit evidence only for this wait's exact registered pane.
    WaitPaneDead {
        name: String,
        registration: Registration,
    },
    /// Observe the registered pane for provider hold reconciliation.
    ProviderObservation {
        name: String,
        registration: Registration,
        capture_screen: bool,
    },
    /// Every pane of one session as `id:index:pid:width:height`.
    Panes {
        name: String,
    },
    /// Prepare the local placeholder for this exact registry mutation.
    CreateClaimed {
        mutation: Mutation,
        history_limit: NonZeroU64,
        environment: BTreeMap<String, String>,
    },
    /// Give these sessions this scrollback.
    SetHistory {
        names: Vec<String>,
        limit: NonZeroU64,
    },
    /// Set a variable of the session's environment, or remove it when `value` is absent.
    SetEnvironment {
        name: String,
        key: String,
        value: Option<Text>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mutation: Option<Mutation>,
    },
    HideStatus {
        name: String,
    },
    /// 24-bit colour for every session of the server.
    TrueColor,
    Mouse {
        name: String,
        on: bool,
    },
    Kill {
        name: String,
    },
    /// End the session: SIGTERM and then SIGKILL to the descendants verified under its live
    /// pane, the pane's own process group, the session by name, SIGKILL to the pane process,
    /// and a wait for each process signalled to be gone. With `only`, nothing is done unless
    /// the live pane is that process, the session is not killed by name, and the end is
    /// confirmed only when tmux shows the pane dead or gone.
    End {
        name: String,
        only: Option<i32>,
    },
    /// Stop the native pane of an existing claim. Removal requires its separate publication.
    EndClaimed {
        mutation: Mutation,
        scope: EndScope,
    },
    /// Process `pid` and its descendants as the process table holds them now, within the
    /// bounds of `reverie_core::pane_end::descendants`. None when `pid` is gone. Signals
    /// nothing.
    Tree {
        pid: i32,
    },
    /// Which of `processes` still run as the same process: the same pid and start time.
    Survivors {
        processes: Vec<Process>,
    },
    /// Restart the original pane held by a mux mutation and publish the observed replacement.
    Respawn(Respawn),
    /// Launch in the prepared pane and publish the observed PID with the admitted metadata.
    LaunchCreated(LaunchCreated),
    /// Keys for the session's active pane, only while its process is `pid`.
    Input {
        name: String,
        pid: i32,
        keys: Keys,
    },
    /// Literal keys and Enter for one pane of a session, by its tmux pane id.
    TeammateInput {
        name: String,
        pane: String,
        text: Text,
    },
    /// The text of a pane's visible screen, with its styles when `escapes`.
    Capture {
        name: String,
        pane: Option<String>,
        escapes: bool,
    },
    /// Observe whether the exact Office pane still shows a sign-in refusal.
    SignIn {
        name: String,
        registration: Registration,
    },
    /// The visible activity screen of an exact registered pane.
    ActivityScreen {
        name: String,
        registration: Registration,
        escapes: bool,
    },
    /// Type a newline into the active registered pane.
    Newline {
        name: String,
        registration: Registration,
        chord: Newline,
    },
    /// A pane's screen, or its scrollback with `history`, as a terminal replays it.
    Replay {
        name: String,
        pane: Option<String>,
        history: Option<History>,
        /// Browser replay must still belong to this registration when the capture returns.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registration: Option<Registration>,
    },
    /// The tmux server's process id and socket path, as `PID|PATH`.
    Server,
    /// Observe the launch generation of this exact local registration.
    ObserveLocalHooks {
        registration: Registration,
        generation: String,
    },
    /// Publish the original observation after the console rechecks application authority.
    PublishLocalHooks {
        registration: Registration,
        ticket: super::RequestId,
    },
    /// Revoke retained evidence and unfinished observations for this registration.
    ClearLocalHooks {
        registration: Registration,
    },
    /// A question to the Docker viewer proof of one registered row, or a change to the
    /// console's own client of it.
    Viewer(Viewer),
    /// Hold one part of a long text, adding to `to` or starting a new one.
    Hold {
        part: String,
        to: Option<Held>,
    },
    /// The next part of a long text the owner answered with.
    Take {
        held: Held,
    },
}

/// The Docker viewer proof of one registered row: that the process in its pane is the one the
/// console launched there, under the tmux server it was launched on, and nothing that took its
/// place. The owner reads every piece of evidence itself from `/proc`, the socket and tmux; the
/// console names the registration and, for its own attach client, that client's process and
/// terminal. Every question answers [`Outcome::Done`], and `false` is a refusal.
///
/// A proof is bound to its [`Registration`] and to the row's placement as it was when the
/// proof was taken (session id, tmux name, owner, process id, Docker placement, remote, mode,
/// working directory and creation time). A replaced pane, a respawn or a reconciliation that
/// notes another process id leaves the row without a proof.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Viewer {
    /// Take the proof of the pane the console has just launched for `registration`.
    /// `command` is the JSON document `{argv, shell, legacy}` of what it launched there.
    Capture {
        registration: Registration,
        command: Text,
    },
    /// Whether the proof and its server are still the original ones. Never proves a live pane.
    Issued { registration: Registration },
    /// Whether the server the proof was taken under still runs, whatever became of the pane:
    /// a dead pane may be launched again on it, and that launch takes a new proof.
    Server { registration: Registration },
    /// Whether the pinned Docker viewer runs in the proven pane.
    Attachable { registration: Registration },
    /// Whether the console's client `pid` on terminal `tty` is the only client of that
    /// terminal, shows the proven pane alone (one window, one pane) and is attached to the
    /// proven server through the proven socket.
    Client {
        registration: Registration,
        pid: u32,
        tty: String,
    },
    /// Detach the console's client `pid` on terminal `tty` from the row's session, when it is
    /// the only client of that terminal. Sends no signal.
    Detach {
        registration: Registration,
        pid: u32,
        tty: String,
    },
    /// Whether tmux was read and lists no client with this process or terminal.
    Gone {
        registration: Registration,
        pid: u32,
        tty: String,
    },
}

/// What an input effect came to.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Effected {
    /// tmux carried it out.
    Applied,
    /// tmux refused it: the pane was not the one named.
    Refused,
    /// No confirmation came: it may or may not have happened.
    Unconfirmed,
}

/// A text the owner answered with: the first part, and the rest when there is more.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Part {
    pub part: String,
    pub rest: Option<Held>,
}

/// The size of a pane and where its cursor is, as a replay saw them.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Geometry {
    pub cols: u32,
    pub rows: u32,
    pub cursor_x: u32,
    pub cursor_y: u32,
    pub history_lines: Option<u32>,
    pub alternate_on: Option<bool>,
}

/// The original pane's liveness on the Office socket.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub enum PaneLiveness {
    Live { pid: i32 },
    Dead,
    Missing,
    Ambiguous,
    Unreadable,
}

impl From<reverie_core::terminal_pane::Liveness> for PaneLiveness {
    fn from(liveness: reverie_core::terminal_pane::Liveness) -> Self {
        use reverie_core::terminal_pane::Liveness;
        match liveness {
            Liveness::Live(pid) => Self::Live { pid },
            Liveness::Dead => Self::Dead,
            Liveness::Missing => Self::Missing,
            Liveness::Ambiguous => Self::Ambiguous,
            Liveness::Unreadable => Self::Unreadable,
        }
    }
}

/// What an effect came to.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Outcome {
    /// Whether tmux carried the effect out, or the answer to a yes-or-no question.
    Done(bool),
    /// A process id, when tmux reported one.
    Pid(Option<i32>),
    /// A confirmed startup pane observation or an unknown result.
    StartupPane(reverie_core::session_terminal::mux_startup::MuxStartupPane),
    RegisteredLiveness(PaneLiveness),
    /// An optional verified screen bracketed by liveness on the same registration.
    ProviderObservation {
        before: PaneLiveness,
        after: PaneLiveness,
        screen: Option<Part>,
    },
    /// A confirmed restart and the new registration published by the terminal owner.
    Respawned(Option<Respawned>),
    /// What an input or launch came to.
    Effected(Effected),
    /// A text, when tmux gave one.
    Text(Option<Part>),
    /// A verdict is absent when the registered pane could not be read.
    SignedOut(Option<bool>),
    /// A replayed pane, when tmux gave one.
    Frame {
        geometry: Option<Geometry>,
        text: Part,
    },
    /// The id a held text goes on under.
    Held(Held),
    /// A one-use reference to the observation retained by the terminal owner.
    LocalHookObservation(Option<super::RequestId>),
    /// What ending a session came to.
    Ended(Ended),
    /// Processes, each with the start time that tells it from a later one with its pid.
    Processes(Vec<Process>),
}

/// A worker viewer may only reconnect to a dead outer pane, even when
/// the calling session normally permits a forced provider restart.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RespawnMode {
    WorkerViewer,
    DeadOnly,
    Force,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Respawn {
    pub mutation: Mutation,
    pub registration: Registration,
    pub owner: Option<String>,
    pub program: Text,
    pub mode: RespawnMode,
    pub boxed: bool,
    pub environment: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Respawned {
    pub registration: Registration,
    pub pid: PanePid,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LaunchCreated {
    pub mutation: Mutation,
    pub program: Text,
    pub boxed: bool,
    pub environment: BTreeMap<String, String>,
    pub row: Text,
}

/// One process as `/proc/PID/stat` gave it: its pid and its start time in clock ticks.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Process {
    pub pid: i32,
    pub start_time: u64,
}

/// What ending a session came to.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Ended {
    /// Nothing was done: the name is not an Office session, or the owner runs inside it.
    Refused,
    /// An end bound to one pane process found another, or none: nothing was signalled.
    Unverified,
    /// A process outlived the wait, or a bound end did not see its pane dead or gone.
    Unconfirmed,
    Ended,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EndScope {
    Session,
    Pane,
}

/// The longest prefix of `text` that fits one part, ending on a character boundary, and
/// what is left.
pub fn split(text: &str) -> (&str, &str) {
    if text.len() <= MAX_PART {
        return (text, "");
    }
    let end = (0..=MAX_PART)
        .rev()
        .find(|end| text.is_char_boundary(*end))
        .unwrap_or(0);
    text.split_at(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_lane_v1::{Frame, MAX_FRAME, Read, Reply, Request, RequestId, prefix};
    use reverie_core::revision::{Generation, JS_SAFE_MAX};
    use serde_json::{Value, json};

    #[test]
    fn effects_keep_the_documented_wire_shape() {
        for (effect, wire) in [
            (Effect::Available, json!("available")),
            (
                Effect::PanePid {
                    name: "reverie-0a1b2c3d".into(),
                },
                json!({"panePid":{"name":"reverie-0a1b2c3d"}}),
            ),
            (
                Effect::Input {
                    name: "reverie-0a1b2c3d".into(),
                    pid: 4242,
                    keys: Keys::Stage {
                        text: Text::Held { held: Held(7) },
                        buffer: "reverie-0123456789ab".into(),
                    },
                },
                json!({"input":{"name":"reverie-0a1b2c3d","pid":4242,"keys":{"stage":{
                    "text":{"held":7},"buffer":"reverie-0123456789ab"}}}}),
            ),
            (
                Effect::SetEnvironment {
                    name: "reverie-0a1b2c3d".into(),
                    key: "KEY".into(),
                    value: Some(Text::Inline("value".into())),
                    mutation: None,
                },
                json!({"setEnvironment":{"name":"reverie-0a1b2c3d","key":"KEY","value":"value"}}),
            ),
            (
                Effect::Hold {
                    part: "abc".into(),
                    to: None,
                },
                json!({"hold":{"part":"abc","to":null}}),
            ),
            (Effect::Server, json!("server")),
            (
                Effect::End {
                    name: "reverie-0a1b2c3d".into(),
                    only: Some(4242),
                },
                json!({"end":{"name":"reverie-0a1b2c3d","only":4242}}),
            ),
            (Effect::Tree { pid: 4242 }, json!({"tree":{"pid":4242}})),
            (
                Effect::Survivors {
                    processes: vec![Process {
                        pid: 4242,
                        start_time: 77,
                    }],
                },
                json!({"survivors":{"processes":[{"pid":4242,"startTime":77}]}}),
            ),
            (
                Effect::ObserveLocalHooks {
                    registration: serde_json::from_value(json!({"sessionId":"s1","generation":2}))
                        .unwrap(),
                    generation: "g1".into(),
                },
                json!({"observeLocalHooks":{"registration":{"sessionId":"s1","generation":2},"generation":"g1"}}),
            ),
            (
                Effect::Viewer(Viewer::Client {
                    registration: serde_json::from_value(json!({"sessionId":"s1","generation":2}))
                        .unwrap(),
                    pid: 5000,
                    tty: "/dev/pts/3".into(),
                }),
                json!({"viewer":{"client":{"registration":{"sessionId":"s1","generation":2},
                    "pid":5000,"tty":"/dev/pts/3"}}}),
            ),
            (
                Effect::Viewer(Viewer::Capture {
                    registration: serde_json::from_value(json!({"sessionId":"s1","generation":2}))
                        .unwrap(),
                    command: Text::Held { held: Held(4) },
                }),
                json!({"viewer":{"capture":{"registration":{"sessionId":"s1","generation":2},
                    "command":{"held":4}}}}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&effect).unwrap(), wire);
            assert_eq!(serde_json::from_value::<Effect>(wire).unwrap(), effect);
        }
    }

    #[test]
    fn outcomes_keep_the_documented_wire_shape() {
        for (outcome, wire) in [
            (Outcome::Done(true), json!({"done":true})),
            (Outcome::Pid(None), json!({"pid":null})),
            (
                Outcome::Effected(Effected::Unconfirmed),
                json!({"effected":"unconfirmed"}),
            ),
            (
                Outcome::Text(Some(Part {
                    part: "a".into(),
                    rest: Some(Held(3)),
                })),
                json!({"text":{"part":"a","rest":3}}),
            ),
            (Outcome::Held(Held(9)), json!({"held":9})),
            (
                Outcome::LocalHookObservation(None),
                json!({"localHookObservation":null}),
            ),
            (
                Outcome::Processes(vec![Process {
                    pid: 9,
                    start_time: 1,
                }]),
                json!({"processes":[{"pid":9,"startTime":1}]}),
            ),
            (
                Outcome::Ended(Ended::Unverified),
                json!({"ended":"unverified"}),
            ),
            (
                Outcome::LocalHookObservation(super::super::RequestId::try_new(9)),
                json!({"localHookObservation":9}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&outcome).unwrap(), wire);
            assert_eq!(serde_json::from_value::<Outcome>(wire).unwrap(), outcome);
        }
    }

    #[test]
    fn an_unknown_field_or_key_is_refused() {
        for wire in [
            json!({"kill":{"name":"reverie-0a","signal":9}}),
            json!({"input":{"name":"reverie-0a","pid":2,"keys":"tab"}}),
            json!({"launch":{"name":"reverie-0a","program":"x","onlyIfDead":false,"boxed":false}}),
            json!({"take":{"held":-1}}),
            json!({"viewer":{"issued":{"registration":{"sessionId":"s1","generation":0}}}}),
            json!({"viewer":{"gone":{"registration":{"sessionId":"s1","generation":1},"pid":-1,"tty":""}}}),
        ] {
            assert!(
                serde_json::from_value::<Effect>(wire.clone()).is_err(),
                "{wire}"
            );
        }
    }

    /// A part of the worst text for JSON, in the largest envelope either side sends, fits one
    /// frame.
    #[test]
    fn a_part_of_control_characters_fits_one_frame_both_ways() {
        let worst = "\u{1}".repeat(MAX_PART * 2);
        let (part, rest) = split(&worst);
        assert_eq!((part.len(), rest.len()), (MAX_PART, MAX_PART));
        let request = Request {
            id: RequestId::try_new(JS_SAFE_MAX).unwrap(),
            operation: Read::Tmux {
                effect: Effect::Hold {
                    part: part.into(),
                    to: Some(Held(u64::MAX)),
                },
            },
        };
        assert!(prefix(&request.encode().unwrap()).is_ok());
        let frame = Frame::Reply {
            id: RequestId::try_new(JS_SAFE_MAX).unwrap(),
            generation: Generation::try_new(JS_SAFE_MAX).unwrap(),
            reply: Reply::Tmux {
                outcome: Outcome::Frame {
                    geometry: Some(Geometry {
                        cols: u32::MAX,
                        rows: u32::MAX,
                        cursor_x: u32::MAX,
                        cursor_y: u32::MAX,
                        history_lines: Some(u32::MAX),
                        alternate_on: Some(false),
                    }),
                    text: Part {
                        part: part.into(),
                        rest: Some(Held(u64::MAX)),
                    },
                },
            },
        };
        assert!(frame.encode().unwrap().len() <= MAX_FRAME);
    }

    #[test]
    fn a_split_never_cuts_a_character() {
        let text = format!("{}é{}", "a".repeat(MAX_PART - 1), "b".repeat(10));
        let (part, rest) = split(&text);
        assert_eq!(part.len(), MAX_PART - 1);
        assert_eq!(format!("{part}{rest}"), text);
        assert_eq!(split("short"), ("short", ""));
        let value: Value = serde_json::to_value(Text::Inline("x".into())).unwrap();
        assert_eq!(value, json!("x"));
    }
}
