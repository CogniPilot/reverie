//! The original pane, effects and receipt of one paired mux write.
use super::super::mux::ACTIVITY_CAPTURES;
use super::{Scope, Target, input};
use reverie_contracts::terminal_lane_v1::{
    Keys, MuxInputEnd, MuxInputReply, Newline, Refusal, Registration,
};
use reverie_host::{
    tmux_input::{BufferName, Input, InputOutcome, revoke_staged_input, start_registered},
    tmux_observation::{RegisteredPane, registered_live_pane},
};
use reverie_pane_activity::first_run::{ScreenKey, ScreenReadOptions, cross_account_copy_step};
use reverie_store::terminal_receipts::{
    Admission, InputFlight, InputOwner, Reservation, SettledEffect, Tag,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::Mutex, time::Instant};

const CLAIM_TIMEOUT: Duration = Duration::from_secs(90);

pub(super) enum Intent {
    Tagged(Tag),
    Internal(String),
}

impl Intent {
    fn reserve(self, owner: &InputOwner, flight: &InputFlight) -> Result<Admission, MuxInputReply> {
        match self {
            Self::Tagged(tag) => owner.reserve_mux_input(flight, tag),
            Self::Internal(fingerprint) => owner.reserve_internal_mux_input(flight, fingerprint),
        }
        .map_err(|_| MuxInputReply::Held)
    }
}

pub(super) struct Active {
    ticket: String,
    closed: AtomicBool,
    state: Mutex<Option<Original>>,
    continuation: Mutex<Option<Continuation>>,
    deadline: Instant,
}

#[derive(Clone)]
struct Binding {
    scope: Scope,
    registration: Registration,
    epoch: u64,
    target: Target,
    pane: RegisteredPane,
    owner: Arc<InputOwner>,
}

struct Continuation {
    binding: Binding,
    receipt: Arc<Reservation>,
}

struct Original {
    binding: Binding,
    flight: InputFlight,
    receipt: Arc<Reservation>,
    buffer: BufferName,
    effects: Progress,
    enter_only: bool,
}

#[derive(Default)]
struct Progress {
    expect_enter: bool,
    visible: bool,
    text: bool,
    entered: bool,
    uncertain: bool,
}

#[derive(Clone, Copy)]
enum KeyEffect {
    Buffer,
    Text,
    Enter,
    Escape,
}

impl Progress {
    fn observe(&mut self, action: KeyEffect, outcome: InputOutcome) {
        if matches!(action, KeyEffect::Buffer) {
            return;
        }
        match outcome {
            InputOutcome::Applied => {
                self.visible = true;
                self.text |= matches!(action, KeyEffect::Text);
                self.entered |= matches!(action, KeyEffect::Enter);
            }
            InputOutcome::Unconfirmed => self.uncertain = true,
            InputOutcome::Refused => {}
        }
    }

    fn effect(&self, requested: MuxInputEnd) -> Option<SettledEffect> {
        if self.uncertain {
            return None;
        }
        match requested {
            MuxInputEnd::Written if self.visible && (!self.expect_enter || self.entered) => {
                Some(SettledEffect::Confirmed)
            }
            MuxInputEnd::Refused if !self.visible => Some(SettledEffect::Refused),
            MuxInputEnd::TypedUnsent if self.expect_enter && self.text && !self.entered => {
                Some(SettledEffect::TypedUnsent)
            }
            _ => None,
        }
    }
}

impl Active {
    pub(super) async fn prepare(
        scope: Scope,
        intent: Intent,
        expect_enter: bool,
    ) -> Result<Arc<Self>, MuxInputReply> {
        let binding = Binding::observe(scope)
            .await
            .ok_or(MuxInputReply::Refused)?;
        let (flight, receipt) = reserve(
            binding.owner.clone(),
            &binding.registration,
            &binding.target.socket,
            intent,
        )
        .await?;
        Self::new(binding, flight, receipt, expect_enter, false)
    }

    pub(super) async fn retry(&self) -> Result<Arc<Self>, MuxInputReply> {
        let mut continuation = self.continuation.lock().await;
        if Instant::now() >= self.deadline {
            return Err(MuxInputReply::Refused);
        }
        let prior = continuation.as_ref().ok_or(MuxInputReply::Refused)?;
        let (flight, receipt) = prior.reserve().await?;
        let binding = prior.binding.clone();
        *continuation = None;
        Self::new(binding, flight, receipt, true, true)
    }

    fn new(
        binding: Binding,
        flight: InputFlight,
        receipt: Reservation,
        expect_enter: bool,
        enter_only: bool,
    ) -> Result<Arc<Self>, MuxInputReply> {
        let ticket = receipt
            .operation_id()
            .ok_or(MuxInputReply::Held)?
            .to_owned();
        let buffer = BufferName::for_receipt(&ticket).ok_or(MuxInputReply::Held)?;
        let active = Arc::new(Self {
            ticket,
            closed: AtomicBool::new(false),
            state: Mutex::new(Some(Original {
                binding,
                flight,
                receipt: Arc::new(receipt),
                buffer,
                effects: Progress {
                    expect_enter,
                    ..Progress::default()
                },
                enter_only,
            })),
            continuation: Mutex::new(None),
            deadline: Instant::now() + CLAIM_TIMEOUT,
        });
        active.expire();
        Ok(active)
    }

    pub(super) fn ticket(&self) -> &str {
        &self.ticket
    }

    pub(super) fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn expire(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let deadline = self.deadline;
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            if let Some(active) = weak.upgrade() {
                let mut state = active.state.lock().await;
                active.closed.store(true, Ordering::Release);
                state.take();
            }
        });
    }

    pub(super) async fn key(&self, keys: Keys) -> Result<MuxInputReply, Refusal> {
        let mut state = self.state.lock().await;
        let original = state.as_mut().ok_or(Refusal::REPLACED)?;
        let (key, action) = original.key(keys)?;
        Ok(original.apply_key(key, action).await)
    }

    pub(super) async fn newline(&self, chord: Newline) -> Result<MuxInputReply, Refusal> {
        let mut state = self.state.lock().await;
        let original = state.as_mut().ok_or(Refusal::REPLACED)?;
        if original.enter_only
            || original.effects.expect_enter
            || original.effects.visible
            || original.effects.uncertain
        {
            return Ok(MuxInputReply::Key {
                effect: super::super::effects::outcome(InputOutcome::Refused),
            });
        }
        // The two allowed chords insert a line break. They do not prove submission,
        // including when the provider's newline chord contains a carriage return.
        Ok(original
            .apply_key(Input::Newline(chord), KeyEffect::Text)
            .await)
    }

    pub(super) async fn copy_decision(
        &self,
        screen: &str,
        selection: &str,
    ) -> Result<MuxInputReply, Refusal> {
        let mut state = self.state.lock().await;
        let original = state.as_mut().ok_or(Refusal::REPLACED)?;
        let Some((key, action)) = original.copy_key(screen, selection).await else {
            return Ok(MuxInputReply::Key {
                effect: super::super::effects::outcome(InputOutcome::Refused),
            });
        };
        Ok(original.apply_key(key, action).await)
    }

    pub(super) async fn finish(&self, requested: MuxInputEnd) -> MuxInputReply {
        let original = self.state.lock().await.take();
        // The original continues to own the store's per-session flight until
        // its buffer and receipt have both been settled.
        self.closed.store(true, Ordering::Release);
        let Some(original) = original else {
            return MuxInputReply::Finished {
                outcome: MuxInputEnd::Unconfirmed,
            };
        };
        let continuation = original.continuation();
        let retry = original.enter_only;
        let outcome = original.finish(requested).await;
        if outcome == MuxInputEnd::Written || (retry && outcome == MuxInputEnd::Refused) {
            *self.continuation.lock().await = continuation;
        }
        MuxInputReply::Finished { outcome }
    }
}

impl Binding {
    async fn observe(scope: Scope) -> Option<Self> {
        let owner = scope.receipts.clone()?;
        let (registration, target, epoch) = scope
            .with_current(false, |session| {
                Target::from_session(session, &scope.target.socket)
                    .map(|target| (session.registration.clone(), target, *scope.input_epoch()))
            })
            .flatten()?;
        let pane = registered_live_pane(&target.socket, target.name.as_str(), target.pane).await?;
        Some(Self {
            scope,
            registration,
            epoch,
            target,
            pane,
            owner,
        })
    }

    fn current<T>(&self, run: impl FnOnce() -> T) -> Option<T> {
        self.scope
            .with_current(false, |session| {
                let epoch = self.scope.input_epoch();
                (session.registration == self.registration && *epoch == self.epoch).then(run)
            })
            .flatten()
    }
}

impl Continuation {
    async fn reserve(&self) -> Result<(InputFlight, Reservation), MuxInputReply> {
        let binding = &self.binding;
        if !binding.pane.processes_current().await || binding.current(|| ()).is_none() {
            return Err(MuxInputReply::Refused);
        }
        let owner = binding.owner.clone();
        let flight = owner
            .begin_input(binding.registration.session_id.as_str())
            .ok_or(MuxInputReply::Held)?;
        let previous = self.receipt.clone();
        tokio::task::spawn_blocking(move || match owner.reserve_mux_retry(&flight, &previous) {
            Ok(Some(receipt)) => Ok((flight, receipt)),
            Ok(None) => Err(MuxInputReply::Refused),
            Err(_) => Err(MuxInputReply::Held),
        })
        .await
        .unwrap_or(Err(MuxInputReply::Held))
    }
}

impl Original {
    async fn apply_key(&mut self, key: Input, action: KeyEffect) -> MuxInputReply {
        let previously_uncertain = self.effects.uncertain;
        // Cancellation can drop the command reply after a key was issued.
        self.effects.uncertain |= !matches!(action, KeyEffect::Buffer);
        let outcome = self.dispatch(key).await;
        self.effects.uncertain = previously_uncertain;
        self.effects.observe(action, outcome);
        MuxInputReply::Key {
            effect: super::super::effects::outcome(outcome),
        }
    }

    async fn copy_key(&self, screen: &str, selection: &str) -> Option<(Input, KeyEffect)> {
        if self.enter_only || self.effects.visible || self.effects.uncertain {
            return None;
        }
        let binding = &self.binding;
        let frame = ACTIVITY_CAPTURES
            .registered_screen(&binding.target.socket, &binding.pane, true)
            .await?;
        let step = cross_account_copy_step(
            &frame.text,
            &ScreenReadOptions {
                composer_mark: Some("shift+tab"),
                composer_glyph: Some("❯"),
                ..ScreenReadOptions::default()
            },
        )?;
        if step.screen.id != screen
            || step.selection != selection
            || self.effects.expect_enter != (step.key == ScreenKey::Confirm)
        {
            return None;
        }
        let key = match step.key {
            ScreenKey::Confirm => (Input::Enter, KeyEffect::Enter),
            arrow => (Input::Literal(arrow.bytes().to_owned()), KeyEffect::Text),
        };
        Some(key)
    }

    fn continuation(&self) -> Option<Continuation> {
        (self.effects.expect_enter && (self.effects.text || self.enter_only)).then(|| {
            Continuation {
                binding: self.binding.clone(),
                receipt: self.receipt.clone(),
            }
        })
    }

    fn key(&self, keys: Keys) -> Result<(Input, KeyEffect), Refusal> {
        if self.enter_only && !matches!(keys, Keys::Enter | Keys::Escape) {
            return Err(Refusal::INVALID);
        }
        let binding = &self.binding;
        let key =
            self.binding
                .scope
                .mux
                .input_keys(&binding.target.name, binding.target.pane, keys)?;
        Ok(match key {
            Input::Literal(_) => (key, KeyEffect::Text),
            Input::Escape => (key, KeyEffect::Escape),
            Input::Enter => (key, KeyEffect::Enter),
            Input::Stage(_, text) => (Input::Stage(self.buffer.clone(), text), KeyEffect::Buffer),
            Input::Paste(_) => (Input::Paste(self.buffer.clone()), KeyEffect::Text),
            Input::Discard(_) => (Input::Discard(self.buffer.clone()), KeyEffect::Buffer),
            _ => return Err(Refusal::INVALID),
        })
    }

    async fn dispatch(&self, key: Input) -> InputOutcome {
        let binding = &self.binding;
        if !binding.pane.processes_current().await {
            return InputOutcome::Refused;
        }
        let issued =
            binding.current(|| start_registered(&binding.target.socket, &binding.pane, key));
        let Some(issued) = issued else {
            return InputOutcome::Refused;
        };
        match issued {
            Some(command) => command.outcome().await,
            None => InputOutcome::Unconfirmed,
        }
    }

    async fn finish(self, requested: MuxInputEnd) -> MuxInputEnd {
        let Some(effect) = self.effects.effect(requested) else {
            return MuxInputEnd::Unconfirmed;
        };
        let binding = &self.binding;
        if !revoke_staged_input(&binding.target.socket, &self.buffer).await {
            return MuxInputEnd::Unconfirmed;
        }
        if matches!(
            effect,
            SettledEffect::Confirmed | SettledEffect::TypedUnsent
        ) && (!binding.pane.processes_current().await || binding.current(|| ()).is_none())
        {
            return MuxInputEnd::Unconfirmed;
        }
        match tokio::task::spawn_blocking(move || {
            self.binding
                .owner
                .settle_input(&self.flight, &self.receipt, effect)
        })
        .await
        {
            Ok(Ok(())) => requested,
            _ => MuxInputEnd::Unconfirmed,
        }
    }
}

async fn reserve(
    owner: Arc<InputOwner>,
    registration: &Registration,
    socket: &str,
    intent: Intent,
) -> Result<(InputFlight, Reservation), MuxInputReply> {
    let flight = owner
        .begin_input(registration.session_id.as_str())
        .ok_or(MuxInputReply::Held)?;
    let (flight, _) = input::retire_previous(&owner, flight, socket)
        .await
        .map_err(|_| MuxInputReply::Held)?;
    tokio::task::spawn_blocking(move || match intent.reserve(&owner, &flight)? {
        Admission::Reserved(receipt) => Ok((flight, receipt)),
        Admission::Capacity => Err(MuxInputReply::Refused),
        _ => Err(MuxInputReply::Held),
    })
    .await
    .unwrap_or(Err(MuxInputReply::Held))
}

#[cfg(test)]
mod tests {
    use super::{InputOutcome, KeyEffect, MuxInputEnd, Progress, SettledEffect};

    #[test]
    fn staged_text_cannot_confirm_a_missing_or_uncertain_enter() {
        let mut progress = Progress {
            expect_enter: true,
            ..Progress::default()
        };
        progress.observe(KeyEffect::Buffer, InputOutcome::Applied);
        assert!(matches!(
            progress.effect(MuxInputEnd::Refused),
            Some(SettledEffect::Refused)
        ));
        progress.observe(KeyEffect::Text, InputOutcome::Applied);
        progress.observe(KeyEffect::Enter, InputOutcome::Refused);
        assert!(progress.effect(MuxInputEnd::Written).is_none());
        assert!(matches!(
            progress.effect(MuxInputEnd::TypedUnsent),
            Some(SettledEffect::TypedUnsent)
        ));
        progress.observe(KeyEffect::Enter, InputOutcome::Unconfirmed);
        assert!(progress.effect(MuxInputEnd::TypedUnsent).is_none());
        progress.observe(KeyEffect::Enter, InputOutcome::Applied);
        assert!(progress.effect(MuxInputEnd::Written).is_none());
    }
}
