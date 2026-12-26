//! The steps of `typeAndSubmit` and `submitAndConfirm`, one effect at a time.
use super::{
    CODEX_GLYPH, CONFIRM_POLL_MS, CONFIRM_WINDOW_MS, SubmitOutcome, TEXT_SHOW_WINDOW_MS,
    TurnSignals, composer_is_empty, prompt_still_in_composer, turn_started,
};
use reverie_core::terminal_composer::{
    MAX_PROMPT_UNITS, MAX_SCREEN_UNITS,
    delivery::{KEY_SETTLE_MS, PasteSettle},
};

/// What the caller does next.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Effect {
    /// Read the styled pane now, synchronously, and resume with [`Input::Screen`]: a key may
    /// depend on it.
    Capture,
    /// Read the pane to watch it (off the event loop is fine); resume with [`Input::Screen`].
    Watch,
    /// Evaluate the write's own gate (still idle, not paused); resume with [`Input::Gate`].
    CheckGate,
    /// Type the text; resume with [`Input::Typed`] (false: nothing reached the pane).
    TypeText,
    Sleep(u64),
    /// Press Enter once, as its own key; resume with [`Input::EnterSent`].
    PressEnter,
    Done(Finish),
}

/// How the flow ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Finish {
    pub outcome: SubmitOutcome,
    /// The text went in and Enter was withheld: it sits unsent, so nothing may press Enter
    /// for it later. Meaningful for a gated write only.
    pub typed_unsent: bool,
    /// The composer was read holding exactly that text.
    pub typed_seen: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Input<'a> {
    Begin,
    Screen(Option<&'a [u16]>),
    Gate(bool),
    Typed(bool),
    Slept,
    EnterSent,
}

/// An input the flow was not waiting for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnexpectedInput;

/// Which gates the write carries.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WriteGate {
    /// An idle-only wake: a still-idle check guards each key.
    pub still_idle: bool,
    /// The write runs under the session's own gate (a capacity retry).
    pub gated: bool,
}

impl WriteGate {
    fn owns_composer(self) -> bool {
        self.still_idle || self.gated
    }
}

#[derive(Clone, Debug)]
enum Phase {
    Start,
    StartTyped,
    InitialScreen,
    TypeGate,
    Typed,
    SettleSleep {
        pending: PasteSettle,
        read_pane: bool,
    },
    SettleScreen(PasteSettle),
    SettledGate,
    HeldBefore,
    ShowText {
        waited: u64,
    },
    ShowGate,
    ShowHeld,
    FirstEnter,
    Turn {
        retry: bool,
        waited: u64,
        seen: Option<bool>,
    },
    RetryHeld,
    RetryGate,
    RetryEnter,
    Finished,
}

/// One write, from the first read to its outcome.
#[derive(Clone, Debug)]
pub struct SubmitFlow {
    text: Option<String>,
    units: usize,
    signals: TurnSignals,
    require_empty: bool,
    gate: WriteGate,
    from_empty: bool,
    held_before: bool,
    phase: Phase,
    logs: Vec<String>,
}

impl SubmitFlow {
    /// A supplied `from_empty` starts confirmation after the text has already been typed.
    pub fn new(
        text: &[u16],
        signals: TurnSignals,
        require_empty: bool,
        gate: WriteGate,
        from_empty: Option<bool>,
    ) -> Self {
        let units = text.len();
        Self {
            text: (units <= MAX_PROMPT_UNITS)
                .then(|| String::from_utf16(text).ok())
                .flatten(),
            units,
            signals,
            require_empty,
            gate,
            from_empty: from_empty.unwrap_or_default(),
            held_before: false,
            phase: if from_empty.is_some() {
                Phase::StartTyped
            } else {
                Phase::Start
            },
            logs: Vec::new(),
        }
    }

    /// Log lines written since the last call.
    pub fn take_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    fn check_ownership(&self) -> bool {
        self.signals.glyph() == CODEX_GLYPH || (self.require_empty && self.gate.owns_composer())
    }

    fn holds(&self, screen: Option<&[u16]>) -> bool {
        let glyph = self.signals.glyph();
        !glyph.is_empty()
            && screen
                .filter(|screen| screen.len() <= MAX_SCREEN_UNITS)
                .and_then(|screen| String::from_utf16(screen).ok())
                .is_some_and(|screen| {
                    prompt_still_in_composer(&screen, self.text.as_deref(), glyph, self.from_empty)
                        == Some(true)
                })
    }

    fn go(&mut self, phase: Phase, effect: Effect) -> Effect {
        self.phase = phase;
        effect
    }

    fn done(&mut self, outcome: SubmitOutcome, typed_unsent: bool, typed_seen: bool) -> Effect {
        self.phase = Phase::Finished;
        Effect::Done(Finish {
            outcome,
            typed_unsent,
            typed_seen,
        })
    }

    /// Enter withheld with the text in the composer.
    fn withheld(&mut self, seen: bool) -> Effect {
        self.done(SubmitOutcome::Unverified, true, seen)
    }

    /// Advance with what the last effect observed.
    pub fn resume(&mut self, input: Input<'_>) -> Result<Effect, UnexpectedInput> {
        let phase = std::mem::replace(&mut self.phase, Phase::Finished);
        match (phase, input) {
            (Phase::Start, Input::Begin) => Ok(self.go(Phase::InitialScreen, Effect::Capture)),
            (Phase::StartTyped, Input::Begin) => Ok(self.go(Phase::HeldBefore, Effect::Capture)),
            (Phase::InitialScreen, Input::Screen(screen)) => Ok(self.initial(screen)),
            (Phase::TypeGate, Input::Gate(open)) => Ok(self.type_gate(open)),
            (Phase::Typed, Input::Typed(typed)) => Ok(self.typed(typed)),
            (
                Phase::SettleSleep {
                    pending,
                    read_pane: true,
                },
                Input::Slept,
            ) => Ok(self.go(Phase::SettleScreen(pending), Effect::Watch)),
            (
                Phase::SettleSleep {
                    pending,
                    read_pane: false,
                },
                Input::Slept,
            ) => Ok(self.settle(pending, None)),
            (Phase::SettleScreen(pending), Input::Screen(screen)) => {
                Ok(self.settle(pending, screen))
            }
            (Phase::SettledGate, Input::Gate(open)) => Ok(self.settled_gate(open)),
            (Phase::HeldBefore, Input::Screen(screen)) => Ok(self.held_before(screen)),
            (Phase::ShowText { waited }, input) => self.show_text(waited, input),
            (Phase::ShowGate, Input::Gate(open)) => Ok(self.show_gate(open)),
            (Phase::ShowHeld, Input::Screen(screen)) => Ok(self.show_held(screen)),
            (Phase::FirstEnter, Input::EnterSent) => Ok(self.watch_turn(false)),
            (
                Phase::Turn {
                    retry,
                    waited,
                    seen,
                },
                input,
            ) => self.turn(retry, waited, seen, input),
            (Phase::RetryHeld, Input::Screen(screen)) => Ok(self.retry_held(screen)),
            (Phase::RetryGate, Input::Gate(open)) => Ok(self.retry_gate(open)),
            (Phase::RetryEnter, Input::EnterSent) => Ok(self.watch_turn(true)),
            (phase, _) => {
                self.phase = phase;
                Err(UnexpectedInput)
            }
        }
    }

    fn initial(&mut self, screen: Option<&[u16]>) -> Effect {
        let glyph = self.signals.glyph();
        self.from_empty = !glyph.is_empty() && composer_is_empty(screen, glyph);
        let must_own = glyph == CODEX_GLYPH || self.gate.owns_composer();
        if self.require_empty && must_own && !self.from_empty {
            return self.done(SubmitOutcome::NotWritten, false, false);
        }
        self.go(Phase::TypeGate, Effect::CheckGate)
    }

    fn type_gate(&mut self, open: bool) -> Effect {
        if !open {
            return self.done(SubmitOutcome::NotWritten, false, false);
        }
        self.go(Phase::Typed, Effect::TypeText)
    }

    fn typed(&mut self, typed: bool) -> Effect {
        if !typed {
            return self.done(SubmitOutcome::NotWritten, false, false);
        }
        let units = u32::try_from(self.units).unwrap_or(u32::MAX);
        self.settle(PasteSettle::new(units, KEY_SETTLE_MS), None)
    }

    fn settle(&mut self, mut pending: PasteSettle, screen: Option<&[u16]>) -> Effect {
        let Some(step) = pending.advance(screen.map(<[u16]>::to_vec)) else {
            return self.go(Phase::SettledGate, Effect::CheckGate);
        };
        self.go(
            Phase::SettleSleep {
                pending,
                read_pane: step.read_pane,
            },
            Effect::Sleep(u64::from(step.delay_ms)),
        )
    }

    fn settled_gate(&mut self, open: bool) -> Effect {
        if !open {
            self.logs.push(
                "the write's gate closed while the text settled (session busy, or a plan move took the composer): Enter withheld, text left unsent"
                    .to_owned(),
            );
            return self.done(SubmitOutcome::NotWritten, true, false);
        }
        self.go(Phase::HeldBefore, Effect::Capture)
    }

    fn held_before(&mut self, screen: Option<&[u16]>) -> Effect {
        self.held_before = self.holds(screen);
        if self.require_empty && self.check_ownership() && !self.held_before {
            return self.go(
                Phase::ShowText { waited: 0 },
                Effect::Sleep(CONFIRM_POLL_MS),
            );
        }
        self.go(Phase::FirstEnter, Effect::PressEnter)
    }

    fn never_showed(&mut self) -> Effect {
        self.logs.push(format!(
            "the composer never showed exactly the typed text ({} chars): Enter withheld, text left unsent",
            self.units
        ));
        self.withheld(false)
    }

    fn show_text(&mut self, waited: u64, input: Input<'_>) -> Result<Effect, UnexpectedInput> {
        match input {
            Input::Slept => Ok(self.go(Phase::ShowText { waited }, Effect::Watch)),
            Input::Screen(screen) if self.holds(screen) => {
                Ok(self.go(Phase::ShowGate, Effect::CheckGate))
            }
            Input::Screen(_) if waited + CONFIRM_POLL_MS < TEXT_SHOW_WINDOW_MS => Ok(self.go(
                Phase::ShowText {
                    waited: waited + CONFIRM_POLL_MS,
                },
                Effect::Sleep(CONFIRM_POLL_MS),
            )),
            Input::Screen(_) => Ok(self.never_showed()),
            _ => {
                self.phase = Phase::ShowText { waited };
                Err(UnexpectedInput)
            }
        }
    }

    fn show_gate(&mut self, open: bool) -> Effect {
        if !open {
            return self.never_showed();
        }
        self.go(Phase::ShowHeld, Effect::Capture)
    }

    fn show_held(&mut self, screen: Option<&[u16]>) -> Effect {
        self.held_before = self.holds(screen);
        if !self.held_before {
            return self.never_showed();
        }
        self.go(Phase::FirstEnter, Effect::PressEnter)
    }

    fn watch_turn(&mut self, retry: bool) -> Effect {
        self.go(
            Phase::Turn {
                retry,
                waited: 0,
                seen: None,
            },
            Effect::Sleep(CONFIRM_POLL_MS),
        )
    }

    fn turn(
        &mut self,
        retry: bool,
        waited: u64,
        seen: Option<bool>,
        input: Input<'_>,
    ) -> Result<Effect, UnexpectedInput> {
        let screen = match input {
            Input::Slept => {
                return Ok(self.go(
                    Phase::Turn {
                        retry,
                        waited,
                        seen,
                    },
                    Effect::Watch,
                ));
            }
            Input::Screen(screen) => screen,
            _ => {
                self.phase = Phase::Turn {
                    retry,
                    waited,
                    seen,
                };
                return Err(UnexpectedInput);
            }
        };
        let seen = turn_started(
            screen,
            self.text.as_deref(),
            &self.signals,
            self.held_before,
            self.from_empty,
        );
        let patient = self.signals.reads_composer();
        let waited = waited + CONFIRM_POLL_MS;
        if seen == Some(true) || (seen.is_none() && !patient) || waited >= CONFIRM_WINDOW_MS {
            return Ok(self.concluded(retry, seen));
        }
        Ok(self.go(
            Phase::Turn {
                retry,
                waited,
                seen,
            },
            Effect::Sleep(CONFIRM_POLL_MS),
        ))
    }

    fn concluded(&mut self, retry: bool, seen: Option<bool>) -> Effect {
        let units = self.units;
        let outcome = match (retry, seen) {
            (true, Some(true)) => SubmitOutcome::StartedAfterRetry,
            (true, _) => SubmitOutcome::NotStarted,
            (false, Some(true)) => SubmitOutcome::Started,
            (false, None) if self.check_ownership() && self.require_empty => {
                self.logs.push(format!(
                    "no sign the text left the composer after Enter ({units} chars): recorded as typed, unsent"
                ));
                return self.withheld(true);
            }
            (false, None) => SubmitOutcome::Unverified,
            (false, Some(false)) if self.check_ownership() => {
                return self.go(Phase::RetryHeld, Effect::Capture);
            }
            (false, Some(false)) => return self.go(Phase::RetryGate, Effect::CheckGate),
        };
        self.logs
            .push(format!("submit {} ({units} chars)", outcome.code()));
        self.done(outcome, false, false)
    }

    fn retry_held(&mut self, screen: Option<&[u16]>) -> Effect {
        if !self.holds(screen) {
            return self.withheld(true);
        }
        self.go(Phase::RetryGate, Effect::CheckGate)
    }

    fn retry_gate(&mut self, open: bool) -> Effect {
        if !open {
            return self.withheld(true);
        }
        self.logs.push(format!(
            "no turn started {CONFIRM_WINDOW_MS} ms after Enter ({} chars), pressing Enter once more",
            self.units
        ));
        self.go(Phase::RetryEnter, Effect::PressEnter)
    }
}
