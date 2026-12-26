use super::{
    CHANGED,
    holds::Selection,
    provider_events::{Dispatch, Options},
    registry::LiveRegistration,
    route_id, session_id,
    wait_output::Timing,
};
use crate::office_http::{
    Office, Problem, Reply, headers::form_arguments, json_reply, read_json_body,
};
use hyper::{Method, Request, Uri, body::Incoming, header};
use reverie_contracts::{
    js_json::{self, Value},
    terminal_api::{
        INPUT_HOLD_SUFFIX, INPUT_RECEIPT_SUFFIX, INPUT_SUFFIX, MAX_INPUT_UNITS,
        TerminalInputReceipt, TerminalInputRequest, input_fingerprint, receipt_query,
        terminal_receipt_subject, valid_input_fingerprint, valid_input_tag,
    },
};
use reverie_core::{
    session_terminal::input::mux,
    terminal_input_receipts::delivery::{plain_prompt, printable_text},
};
use reverie_host::{
    tmux_input::{BufferName, Input, InputOutcome, start_registered},
    tmux_observation::office_socket_name,
};
use reverie_store::terminal_receipts::{self, Admission, Reservation, SettledEffect, State, Tag};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, mpsc, oneshot};
use zeroize::Zeroizing;

const INVALID: Problem = Problem::new(
    400,
    "Expected terminal input, an exact client ID and a safe sequence",
);
const BUSY: Problem = Problem::new(
    503,
    "Terminal input receipts are unavailable. Check the original request",
);
const MODE: Problem = Problem::new(
    409,
    "This Office supports raw input and Claude or Codex prompt submission to registered local panes",
);
const HELD: Problem = Problem::new(409, "Terminal input is held. Inspect the original receipt");
const TYPED_UNSENT: Problem = Problem::new(409, "The original text remains unsent in the composer");
const NOT_ISSUED: Problem = Problem::new(
    409,
    "The registered terminal could not accept this request. Nothing was typed",
);

pub(in crate::office_http) enum Route {
    Send(String),
    Receipt { id: String, query: Option<String> },
    Hold { id: String, release: bool },
}

impl Route {
    pub(super) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if matches!(*method, Method::GET | Method::POST)
            && let Some(id) = route_id(uri, INPUT_HOLD_SUFFIX)
        {
            return Some(Self::Hold {
                id: id.to_owned(),
                release: *method == Method::POST,
            });
        }
        match *method {
            Method::POST => route_id(uri, INPUT_SUFFIX).map(|id| Self::Send(id.to_owned())),
            Method::GET => route_id(uri, INPUT_RECEIPT_SUFFIX).map(|id| Self::Receipt {
                id: id.to_owned(),
                query: uri.query().map(str::to_owned),
            }),
            _ => None,
        }
    }
}

struct Payload {
    intent: Intent,
    tag: Tag,
}

enum Intent {
    Raw(String),
    Submit { text: String, idle_only: bool },
}

impl Intent {
    fn from_input(units: &[u16], use_mux: Option<bool>, idle_only: bool) -> Result<Self, Problem> {
        if !use_mux.unwrap_or_else(|| plain_prompt(units)) {
            if idle_only {
                return Err(MODE);
            }
            return Ok(Self::Raw(String::from_utf16_lossy(units)));
        }
        let request = mux::prepare(units, false, idle_only, true).ok_or(MODE)?;
        if !printable_text(&request.text) {
            return Err(INVALID);
        }
        Ok(Self::Submit {
            text: String::from_utf16(&request.text).map_err(|_| INVALID)?,
            idle_only,
        })
    }
}

impl Payload {
    async fn read(
        request: Request<Incoming>,
        timing: &Timing,
    ) -> Result<(Self, Option<Options>), Problem> {
        let body = read_json_body(request, 6 * MAX_INPUT_UNITS + 4096).await?;
        let input: TerminalInputRequest = serde_json::from_slice(&body).map_err(|_| INVALID)?;
        if !valid_input_tag(&input.client_id, input.seq) || input.wait_timeout == Some(0) {
            return Err(INVALID);
        }
        let units = match js_json::parse(input.input.get(), 1).map_err(|_| INVALID)? {
            Value::String(units) if (1..=MAX_INPUT_UNITS).contains(&units.len()) => units,
            _ => return Err(INVALID),
        };
        let wait = Options::from_submission(input.wait.as_ref(), input.wait_timeout, timing)?;
        let idle_only = input.if_idle.unwrap_or_default();
        let intent = Intent::from_input(&units, input.use_mux, idle_only)?;
        if wait.is_some() && !matches!(intent, Intent::Submit { .. }) {
            return Err(Problem::new(
                409,
                "Provider waits require a prompt submission",
            ));
        }
        let fingerprint = input_fingerprint(&units, None, input.use_mux, idle_only, false);
        Ok((
            Self {
                intent,
                tag: Tag {
                    client_id: input.client_id,
                    seq: input.seq,
                    fingerprint,
                },
            },
            wait,
        ))
    }
}

enum Delivery {
    Confirmed { duplicate: bool },
    Verify(Box<composer::Submission>, Reservation),
}

enum DeliveryReply {
    Pending,
    Confirmed { duplicate: bool },
}

impl Office {
    pub(super) async fn terminal_input(
        self: &Arc<Self>,
        route: Route,
        same_origin: bool,
        token: Option<&str>,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        if request.method() == Method::POST && !same_origin {
            return Err(Problem::ORIGIN);
        }
        self.require_mux_owner(token).await?;
        let permit = self
            .terminals
            .requests
            .clone()
            .try_acquire_owned()
            .map_err(|_| BUSY)?;
        match route {
            Route::Send(raw) => {
                let id = session_id(&raw)?;
                let (payload, wait) = Payload::read(request, &self.terminals.wait_timing).await?;
                self.send_input(id, token, payload, wait, permit, long_response)
                    .await
            }
            Route::Receipt { id, query } => {
                self.read_terminal_input(session_id(&id)?, token, query)
                    .await
            }
            Route::Hold { id, release } => {
                self.input_hold(session_id(&id)?, token, release, request)
                    .await
            }
        }
    }

    async fn send_input(
        self: &Arc<Self>,
        id: String,
        token: Option<&str>,
        payload: Payload,
        wait: Option<Options>,
        permit: OwnedSemaphorePermit,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        if let Some(options) = wait {
            return self
                .submit_and_wait(
                    wait::Send {
                        id,
                        payload,
                        options,
                    },
                    token,
                    permit,
                    long_response,
                )
                .await;
        }
        let submit = matches!(payload.intent, Intent::Submit { .. });
        let tag = payload.tag.clone();
        match self
            .start_terminal_delivery(id, token, payload, permit, None)
            .await?
        {
            DeliveryReply::Confirmed { duplicate } if !submit => Ok(applied(&tag, duplicate)),
            _ => Ok(pending()),
        }
    }

    async fn start_terminal_delivery(
        self: &Arc<Self>,
        id: String,
        token: Option<&str>,
        payload: Payload,
        permit: OwnedSemaphorePermit,
        dispatch: Option<Dispatch>,
    ) -> Result<DeliveryReply, Problem> {
        let permit = if matches!(payload.intent, Intent::Submit { .. }) {
            drop(permit);
            self.terminals
                .submissions
                .clone()
                .try_acquire_owned()
                .map_err(|_| BUSY)?
        } else {
            permit
        };
        let flight = self.input_owner.begin_input(&id).ok_or(HELD)?;
        let office = self.clone();
        let token = token.map(|token| Zeroizing::new(token.to_owned()));
        let (send, response) = oneshot::channel();
        // Delivery owns its permit independently of the client's connection.
        tokio::spawn(async move {
            let (_flight, _permit) = (flight, permit);
            let token = token.as_deref().map(String::as_str);
            office
                .deliver_terminal_input(id, token, payload, dispatch, send)
                .await;
        });
        response.await.map_err(|_| HELD)?
    }

    async fn deliver_terminal_input(
        &self,
        id: String,
        token: Option<&str>,
        payload: Payload,
        dispatch: Option<Dispatch>,
        send: oneshot::Sender<Result<DeliveryReply, Problem>>,
    ) {
        match self
            .send_terminal_input(id.clone(), token, payload, dispatch.as_ref())
            .await
        {
            Ok(Delivery::Verify(submission, reservation)) => {
                self.finish_composer_delivery(id, token, *submission, reservation, dispatch, send)
                    .await;
            }
            Ok(Delivery::Confirmed { duplicate }) => {
                let _ = send.send(Ok(DeliveryReply::Confirmed { duplicate }));
            }
            Err(problem) => {
                let _ = send.send(Err(problem));
            }
        }
    }

    async fn finish_composer_delivery(
        &self,
        id: String,
        token: Option<&str>,
        submission: composer::Submission,
        reservation: Reservation,
        dispatch: Option<Dispatch>,
        send: oneshot::Sender<Result<DeliveryReply, Problem>>,
    ) {
        if let Some(dispatch) = dispatch {
            let confirmed = self
                .verify_submission(id, token, submission, reservation, Some(&dispatch))
                .await;
            let _ = send.send(confirmed.map(|()| DeliveryReply::Confirmed { duplicate: false }));
        } else {
            let _ = send.send(Ok(DeliveryReply::Pending));
            let _ = self
                .verify_submission(id, token, submission, reservation, None)
                .await;
        }
    }

    async fn send_terminal_input(
        &self,
        id: String,
        token: Option<&str>,
        Payload { intent, tag }: Payload,
        dispatch: Option<&Dispatch>,
    ) -> Result<Delivery, Problem> {
        let selected = self.recovery_selection(&id).await?;
        let pane = self
            .confirm_recovery_pane(&id, &selected, token)
            .await?
            .ok_or(CHANGED)?;
        if let Some(dispatch) = dispatch
            && !dispatch.current(self, &pane, token).await
        {
            return Err(CHANGED);
        }
        let subject = receipt_subject(&selected, Some(&pane));
        let lookup = id.clone();
        let owner = self.input_owner.clone();
        let admitted = self
            .reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                terminal_receipts::reserve(root, &lookup, tag, subject).map_err(|_| ())
            })
            .await
            .map_err(|_| BUSY)?;
        let reservation = match admitted {
            Admission::Confirmed => {
                return self
                    .same_input_pane(&id, &selected, &pane, token)
                    .await
                    .then_some(Delivery::Confirmed { duplicate: true })
                    .ok_or(CHANGED);
            }
            Admission::Reserved(reservation) => reservation,
            Admission::TypedUnsent => return Err(TYPED_UNSENT),
            Admission::Held | Admission::Busy => return Err(HELD),
            Admission::Capacity => return Err(BUSY),
        };
        self.dispatch_reserved_input(id, selected, pane, token, intent, reservation)
            .await
    }

    async fn dispatch_reserved_input(
        &self,
        id: String,
        selected: Selection,
        pane: LiveRegistration,
        token: Option<&str>,
        intent: Intent,
        reservation: Reservation,
    ) -> Result<Delivery, Problem> {
        let buffer = reservation
            .operation_id()
            .and_then(BufferName::for_receipt)
            .ok_or(HELD)?;
        let (outcome, submission) = match intent {
            Intent::Submit { text, idle_only } => {
                let submission = composer::Submission::new(selected, pane, buffer, text, idle_only);
                let outcome = self.stage_submission(&id, token, &submission).await;
                if outcome == InputOutcome::Applied {
                    return Ok(Delivery::Verify(Box::new(submission), reservation));
                }
                (
                    outcome,
                    Some(if idle_only {
                        composer::IDLE_UNSAFE
                    } else {
                        composer::DRAFT_UNSAFE
                    }),
                )
            }
            Intent::Raw(text) => (
                self.dispatch_terminal_input(
                    &id,
                    &selected,
                    &pane,
                    token,
                    StagedInput::Raw { buffer, text },
                )
                .await,
                None,
            ),
        };
        let (reply, settlement) = match outcome {
            InputOutcome::Unconfirmed => return Err(HELD),
            InputOutcome::Refused => (
                Err(submission.unwrap_or(NOT_ISSUED)),
                SettledEffect::Refused,
            ),
            InputOutcome::Applied => (
                Ok(Delivery::Confirmed { duplicate: false }),
                SettledEffect::Confirmed,
            ),
        };
        self.settle_terminal_input(id, reservation, settlement)
            .await?;
        reply
    }

    async fn stage_input(&self, pane: &LiveRegistration, buffer: BufferName, text: String) -> bool {
        match start_registered(
            &office_socket_name(),
            &pane.pane,
            Input::Stage(buffer, text),
        ) {
            Some(effect) => effect.confirmed().await,
            None => false,
        }
    }

    async fn dispatch_terminal_input(
        &self,
        id: &str,
        selected: &Selection,
        pane: &LiveRegistration,
        token: Option<&str>,
        input: StagedInput,
    ) -> InputOutcome {
        let (text, paste) = input.into_paste();
        let buffer = paste.buffer.clone();
        let staged = self.stage_input(pane, buffer.clone(), text).await;
        self.dispatch_staged_input(id, selected, pane, token, paste, staged)
            .await
    }

    async fn dispatch_staged_input(
        &self,
        id: &str,
        selected: &Selection,
        pane: &LiveRegistration,
        token: Option<&str>,
        paste: StagedPaste,
        staged: bool,
    ) -> InputOutcome {
        let provider_current = match &paste.dispatch {
            Some(dispatch) if staged => dispatch.current(self, pane, token).await,
            _ => staged,
        };
        let outcome = if provider_current && self.same_input_pane(id, selected, pane, token).await {
            if let Some(effect) = self
                .write_registered_pane(
                    id,
                    selected,
                    pane,
                    paste.command,
                    paste.composer.as_ref(),
                    |authority| {
                        paste
                            .dispatch
                            .as_ref()
                            .is_none_or(|dispatch| dispatch.enter(authority))
                    },
                )
                .await
            {
                effect.outcome().await
            } else {
                InputOutcome::Refused
            }
        } else {
            InputOutcome::Refused
        };
        if outcome != InputOutcome::Applied {
            if let Some(discard) = start_registered(
                &office_socket_name(),
                &pane.pane,
                Input::Discard(paste.buffer),
            ) {
                let _ = discard.confirmed().await;
            }
        } else if !self.same_input_pane(id, selected, pane, token).await {
            return InputOutcome::Unconfirmed;
        }
        outcome
    }

    async fn same_input_pane(
        &self,
        id: &str,
        selection: &Selection,
        pane: &LiveRegistration,
        token: Option<&str>,
    ) -> bool {
        let confirmed = self
            .confirm_recovery_pane(id, selection, token)
            .await
            .ok()
            .flatten()
            .as_ref()
            == Some(pane);
        confirmed && self.check_input_owner().await.is_ok()
    }

    async fn check_input_owner(&self) -> Result<(), Problem> {
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| owner.check(root).map_err(|_| ()))
            .await
            .map_err(|_| BUSY)
    }

    async fn settle_terminal_input(
        &self,
        id: String,
        reservation: Reservation,
        effect: SettledEffect,
    ) -> Result<(), Problem> {
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                terminal_receipts::settle_effect(root, &id, &reservation, effect).map_err(|_| ())
            })
            .await
            .map_err(|_| HELD)
    }

    async fn read_terminal_input(
        &self,
        id: String,
        token: Option<&str>,
        query: Option<String>,
    ) -> Result<Reply, Problem> {
        let tag = receipt_tag(query.as_deref()).ok_or(INVALID)?;
        let selected = self.recovery_selection(&id).await?;
        let pane = self.confirm_recovery_pane(&id, &selected, token).await?;
        let subject = receipt_subject(&selected, pane.as_ref());
        let target = tag.clone();
        let lookup = id.clone();
        let owner = self.input_owner.clone();
        let state = self
            .reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                terminal_receipts::lookup(root, &lookup, &target, &subject).map_err(|_| ())
            })
            .await
            .map_err(|_| BUSY)?;
        if matches!(state, State::Confirmed | State::TypedUnsent)
            && self.confirm_recovery_pane(&id, &selected, token).await? != pane
        {
            return Err(CHANGED);
        }
        self.require_mux_owner(token).await?;
        Ok(input_reply(receipt_view(
            &tag,
            state,
            self.input_owner.input_active(&id),
        )))
    }
}

fn input_reply(data: impl serde::Serialize) -> Reply {
    let mut result = json_reply(200, &json!({"success":true,"data":data}));
    result.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    result.headers_mut().insert(
        header::VARY,
        header::HeaderValue::from_static("Cookie, Authorization"),
    );
    result
}

fn receipt_subject(selected: &Selection, pane: Option<&LiveRegistration>) -> String {
    terminal_receipt_subject(
        pane.map(LiveRegistration::receipt_subject),
        selected.owner(),
        selected.mode(),
    )
}

fn receipt_tag(query: Option<&str>) -> Option<Tag> {
    let fields = form_arguments(query)?;
    if fields.len() != 3 {
        return None;
    }
    let client = fields.get("clientId")?.as_str()?;
    let raw = fields.get("seq")?.as_str()?;
    let seq = receipt_query::sequence(raw)?;
    let fingerprint = fields.get("fingerprint")?.as_str()?;
    (valid_input_tag(client, seq) && valid_input_fingerprint(fingerprint)).then(|| Tag {
        client_id: client.into(),
        seq,
        fingerprint: fingerprint.into(),
    })
}

fn receipt_view(tag: &Tag, state: State, in_flight: bool) -> TerminalInputReceipt<'_> {
    TerminalInputReceipt {
        version: 1,
        client_id: &tag.client_id,
        seq: tag.seq,
        fingerprint: &tag.fingerprint,
        state: match state {
            State::Confirmed => "confirmed",
            State::TypedUnsent => "typed-unsent",
            State::Reserved if in_flight => "pending",
            State::Reserved | State::Held => "held",
            State::Unknown => "unknown",
        },
    }
}

fn applied(tag: &Tag, duplicate: bool) -> Reply {
    let receipt = receipt_view(tag, State::Confirmed, false);
    json_reply(
        200,
        &json!({"success":true,"data":{"delivered":true,"duplicate":duplicate,"receipt":receipt}}),
    )
}

fn pending() -> Reply {
    input_reply(json!({"pending": true}))
}

enum StagedInput {
    Raw { buffer: BufferName, text: String },
    Composer { buffer: BufferName, text: String },
}

struct StagedPaste {
    buffer: BufferName,
    command: Input,
    dispatch: Option<Dispatch>,
    composer: Option<reverie_contracts::tmux_panes::PaneGeometry>,
}

impl StagedInput {
    fn into_paste(self) -> (String, StagedPaste) {
        let (buffer, text, command) = match self {
            Self::Raw { buffer, text } => (buffer.clone(), text, Input::RawPaste(buffer)),
            Self::Composer { buffer, text } => (buffer.clone(), text, Input::Paste(buffer)),
        };
        (
            text,
            StagedPaste {
                buffer,
                command,
                dispatch: None,
                composer: None,
            },
        )
    }
}

mod composer;
mod recovery;
mod wait;
