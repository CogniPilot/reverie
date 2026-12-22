//! The tmux effects the console asks the owner to carry out, and the long texts held between
//! their parts.
//!
//! The console decides whether an effect may happen; the owner carries it out on the Office
//! socket and reports what it came to. Every command is built from fixed words and checked
//! values by `reverie_host`, so a lane request can name a session, a key or a buffer but
//! never a tmux command. See `reverie_contracts::terminal_lane_v1::Effect`.
use reverie_contracts::terminal_lane_v1::{
    Effect, Effected, Ended, Geometry, Held, History, Hooks, Keys, Outcome, Part, Process, Refusal,
    Text, Viewer, split,
};
use reverie_host::{
    tmux_input::{self, BufferName, Input, InputOutcome},
    tmux_launch::{self, PaneLaunch},
    tmux_observation::{
        self, PaneCaptures, PaneEnd, RemotePaneHistory, ReplayMode, SessionEffect, TmuxSessionSetup,
    },
};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Mutex, PoisonError},
};

#[cfg(test)]
mod tests;

/// What an effect came to, when the host has carried it out.
pub type Effecting<'a> = Pin<Box<dyn Future<Output = Outcome> + Send + 'a>>;

/// The most long texts held at once, and the most bytes they hold together. A text past
/// either bound pushes out the oldest: a console that never takes its rest costs nothing.
const MAX_HELD: usize = 16;
const MAX_HELD_BYTES: usize = 32 * 1024 * 1024;

/// Long texts between their parts, in the order they were begun.
#[derive(Default)]
pub(super) struct HeldTexts(Mutex<Texts>);

#[derive(Default)]
struct Texts {
    last: u64,
    texts: VecDeque<(Held, String)>,
}

impl Texts {
    fn bytes(&self) -> usize {
        self.texts.iter().map(|(_, text)| text.len()).sum()
    }

    fn keep(&mut self, held: Held, text: String) {
        self.texts.push_back((held, text));
        while self.texts.len() > MAX_HELD || self.bytes() > MAX_HELD_BYTES {
            self.texts.pop_front();
        }
    }

    fn remove(&mut self, held: Held) -> Option<String> {
        let at = self.texts.iter().position(|(id, _)| *id == held)?;
        self.texts.remove(at).map(|(_, text)| text)
    }

    fn next(&mut self) -> Held {
        self.last = self.last.wrapping_add(1).max(1);
        Held(self.last)
    }
}

impl HeldTexts {
    fn texts(&self) -> std::sync::MutexGuard<'_, Texts> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Add one part to the text `to`, or begin a new one. A text the owner no longer holds
    /// is refused, so its effect never runs on a text cut short.
    pub(super) fn hold(&self, part: String, to: Option<Held>) -> Result<Outcome, Refusal> {
        let mut texts = self.texts();
        let (held, text) = match to {
            Some(held) => {
                let mut text = texts.remove(held).ok_or(Refusal::INVALID)?;
                text.push_str(&part);
                (held, text)
            }
            None => (texts.next(), part),
        };
        texts.keep(held, text);
        Ok(Outcome::Held(held))
    }

    /// The next part of a long text the owner answered with.
    pub(super) fn take(&self, held: Held) -> Result<Outcome, Refusal> {
        let text = self.texts().remove(held).ok_or(Refusal::INVALID)?;
        Ok(Outcome::Text(Some(self.part(text))))
    }

    /// `text` as its first part, holding the rest when there is more.
    fn part(&self, mut text: String) -> Part {
        let (first, _) = split(&text);
        if first.len() == text.len() {
            return Part {
                part: text,
                rest: None,
            };
        }
        let rest = text.split_off(first.len());
        let mut texts = self.texts();
        let held = texts.next();
        texts.keep(held, rest);
        Part {
            part: text,
            rest: Some(held),
        }
    }

    /// The effect with every held text it names in place. Each is used once.
    pub(super) fn resolve(&self, mut effect: Effect) -> Result<Effect, Refusal> {
        let mut texts = self.texts();
        let mut place = |text: &mut Text| -> Result<(), Refusal> {
            if let Text::Held { held } = text {
                *text = Text::Inline(texts.remove(*held).ok_or(Refusal::INVALID)?);
            }
            Ok(())
        };
        match &mut effect {
            Effect::SetEnvironment {
                value: Some(text), ..
            }
            | Effect::Launch { program: text, .. }
            | Effect::TeammateInput { text, .. }
            | Effect::Viewer(Viewer::Capture { command: text, .. })
            | Effect::Input {
                keys: Keys::Literal { text } | Keys::Stage { text, .. },
                ..
            } => place(text)?,
            Effect::Replay {
                history: Some(history),
                ..
            } => {
                for text in [&mut history.scrollback, &mut history.screen]
                    .into_iter()
                    .flatten()
                {
                    place(text)?;
                }
            }
            _ => {}
        }
        Ok(effect)
    }

    /// The host's outcome with each long text cut into its first part and a held rest.
    pub(super) fn answer(&self, outcome: Outcome) -> Outcome {
        match outcome {
            Outcome::Text(Some(text)) => Outcome::Text(Some(self.part(text.part))),
            Outcome::Frame { geometry, text } => Outcome::Frame {
                geometry,
                text: self.part(text.part),
            },
            outcome => outcome,
        }
    }
}

/// The text of an effect the owner has resolved. A held text left in place is no text.
fn inline(text: &Text) -> Option<&str> {
    match text {
        Text::Inline(text) => Some(text),
        Text::Held { .. } => None,
    }
}

fn whole(text: String) -> Part {
    Part {
        part: text,
        rest: None,
    }
}

/// What the installed host keeps between effects on one socket.
#[derive(Default)]
pub(super) struct Installed {
    setup: TmuxSessionSetup,
    captures: PaneCaptures,
}

impl Installed {
    /// Carry out one resolved effect on `socket`.
    pub(super) async fn carry_out(&self, socket: &str, effect: Effect) -> Outcome {
        match effect {
            Effect::Available => Outcome::Done(tmux_observation::available().await),
            Effect::Exists { name } => {
                Outcome::Done(tmux_observation::local_session_exists(socket, &name).await)
            }
            Effect::PanePid { name } => {
                Outcome::Pid(tmux_observation::active_pane_pid(socket, &name).await)
            }
            Effect::PaneDead { name } => {
                Outcome::Done(tmux_observation::active_pane_dead(socket, &name).await)
            }
            Effect::ServerPid => Outcome::Pid(tmux_observation::server_pid(socket).await),
            Effect::Server => {
                Outcome::Text(tmux_observation::server_socket(socket).await.map(whole))
            }
            Effect::End { name, only } => Outcome::Ended(
                match tmux_observation::end_pane(socket, &name, only).await {
                    PaneEnd::Refused => Ended::Refused,
                    PaneEnd::Unverified => Ended::Unverified,
                    PaneEnd::Unconfirmed => Ended::Unconfirmed,
                    PaneEnd::Ended => Ended::Ended,
                },
            ),
            Effect::Tree { pid } => {
                Outcome::Processes(processes(tmux_observation::process_tree(pid).await))
            }
            Effect::Survivors { processes: tree } => {
                let tree: Vec<_> = tree.iter().map(|p| (p.pid, p.start_time)).collect();
                Outcome::Processes(processes(tmux_observation::still_running(&tree)))
            }
            Effect::ProviderHooks {
                name,
                pid,
                generation,
            } => Outcome::Hooks(provider_hooks(socket, &name, pid, &generation).await),
            // A proof is bound to a registered row, and only the owner of the registry holds one.
            Effect::Viewer(_) => Outcome::Done(false),
            Effect::Liveness => Outcome::Text(tmux_observation::liveness(socket).await.map(whole)),
            Effect::Panes { name } => Outcome::Text(
                tmux_observation::session_panes(socket, &name)
                    .await
                    .map(whole),
            ),
            Effect::Create {
                name,
                history_limit,
                environment,
            } => Outcome::Done(
                self.setup
                    .create(
                        socket,
                        &name,
                        history_limit,
                        environment.into_iter().collect(),
                    )
                    .await,
            ),
            Effect::SetHistory { names, limit } => {
                self.setup.set_history(socket, names, limit).await;
                Outcome::Done(true)
            }
            Effect::Capture {
                name,
                pane,
                escapes,
            } => Outcome::Text(
                tmux_observation::capture_text(socket, &name, pane.as_deref(), escapes)
                    .await
                    .map(whole),
            ),
            Effect::Replay {
                name,
                pane,
                history,
                registration: _,
            } => self.replay(socket, &name, pane.as_deref(), history).await,
            effect => effected(socket, effect).await,
        }
    }

    async fn replay(
        &self,
        socket: &str,
        name: &str,
        pane: Option<&str>,
        history: Option<History>,
    ) -> Outcome {
        let mode = match history {
            None => ReplayMode::Visible,
            Some(history) => ReplayMode::Scrollback {
                lines: history.lines,
                max_bytes: history.max_bytes,
                remote: match history.scrollback.as_ref().map(inline) {
                    None => None,
                    Some(None) => return Outcome::Text(None),
                    Some(Some(scrollback)) => Some(RemotePaneHistory {
                        scrollback: scrollback.to_owned(),
                        screen: history.screen.as_ref().and_then(inline).map(str::to_owned),
                    }),
                },
            },
        };
        match self.captures.replay(socket, name, pane, mode).await {
            Some(frame) => Outcome::Frame {
                geometry: frame.geometry.map(|geometry| Geometry {
                    cols: geometry.cols,
                    rows: geometry.rows,
                    cursor_x: geometry.cursor_x,
                    cursor_y: geometry.cursor_y,
                    history_lines: geometry.history_lines,
                    alternate_on: geometry.alternate_on,
                }),
                text: whole(frame.text),
            },
            None => Outcome::Text(None),
        }
    }
}

/// The effects that change a session, its pane or the server.
async fn effected(socket: &str, effect: Effect) -> Outcome {
    match effect {
        Effect::SetEnvironment { name, key, value } => {
            let value = match value.as_ref().map(inline) {
                Some(None) => return Outcome::Done(false),
                value => value.flatten(),
            };
            let change = SessionEffect::SetEnvironment {
                name: &name,
                key: &key,
                value,
            };
            Outcome::Done(tmux_observation::apply(socket, change).await)
        }
        Effect::HideStatus { name } => Outcome::Done(
            tmux_observation::apply(socket, SessionEffect::HideStatus { name: &name }).await,
        ),
        Effect::TrueColor => {
            Outcome::Done(tmux_observation::apply(socket, SessionEffect::TrueColor).await)
        }
        Effect::Mouse { name, on } => Outcome::Done(
            tmux_observation::apply(socket, SessionEffect::Mouse { name: &name, on }).await,
        ),
        Effect::Kill { name } => Outcome::Done(
            tmux_observation::apply(socket, SessionEffect::Kill { name: &name }).await,
        ),
        Effect::Launch {
            name,
            program,
            only_if_dead,
            boxed,
            environment,
        } => {
            let Some(program) = inline(&program) else {
                return Outcome::Effected(Effected::Unconfirmed);
            };
            let launch = PaneLaunch {
                program: program.to_owned(),
                only_if_dead,
                boxed,
                environment: environment.into_iter().collect::<HashMap<_, _>>(),
            };
            match tmux_launch::start(socket, &name, launch) {
                Some(issued) => Outcome::Effected(outcome(issued.outcome().await)),
                None => Outcome::Effected(Effected::Unconfirmed),
            }
        }
        Effect::Input { name, pid, keys } => {
            let issued = input(keys).and_then(|keys| tmux_input::start(socket, &name, pid, keys));
            match issued {
                Some(issued) => Outcome::Effected(outcome(issued.outcome().await)),
                None => Outcome::Effected(Effected::Unconfirmed),
            }
        }
        Effect::TeammateInput { name, pane, text } => Outcome::Done(match inline(&text) {
            Some(text) => tmux_input::write_teammate(socket, &name, &pane, text).await,
            None => false,
        }),
        // Questions, and the parts of long texts, are answered before an effect gets here.
        _ => Outcome::Done(false),
    }
}

pub(super) fn outcome(outcome: InputOutcome) -> Effected {
    match outcome {
        InputOutcome::Applied => Effected::Applied,
        InputOutcome::Refused => Effected::Refused,
        InputOutcome::Unconfirmed => Effected::Unconfirmed,
    }
}

/// The keys as the host types them. A buffer name the console never makes is no input.
pub(super) fn input(keys: Keys) -> Option<Input> {
    Some(match keys {
        Keys::Literal { text } => Input::Literal(inline(&text)?.to_owned()),
        Keys::Enter => Input::Enter,
        Keys::Escape => Input::Escape,
        Keys::Stage { text, buffer } => {
            Input::Stage(BufferName::parse(buffer)?, inline(&text)?.to_owned())
        }
        Keys::Paste { buffer } => Input::Paste(BufferName::parse(buffer)?),
        Keys::Discard { buffer } => Input::Discard(BufferName::parse(buffer)?),
    })
}

/// The provider hooks of the live local pane `pid` of session `name`, when its launch
/// environment holds the generation the console launched it with.
fn processes(found: Vec<(i32, u64)>) -> Vec<Process> {
    found
        .into_iter()
        .map(|(pid, start_time)| Process { pid, start_time })
        .collect()
}

async fn provider_hooks(socket: &str, name: &str, pid: i32, generation: &str) -> Option<Hooks> {
    let witness = tmux_observation::observe_provider_hooks(socket, name, pid).await?;
    witness.matches_generation(generation).then(|| Hooks {
        pane: witness.binding().pane().to_owned(),
        generation: witness.binding().generation().to_owned(),
    })
}
