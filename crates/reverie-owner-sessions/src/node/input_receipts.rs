//! Private Node adapter for Rust terminal input receipts.
use napi::{Error, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::terminal_api::receipt_query;
use reverie_core::terminal_input_receipts::{
    InputEffect, InputIntent, InputReceipt, InputReceiptId, InputReceipts, InputReplay,
    InputSubject,
    delivery::{AttemptError, InputAttempt, InputDelivery, InputPath, WriteFault, plain_prompt},
};
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};

#[napi(object, object_from_js = false)]
pub struct OfficeInputReceiptQuery {
    pub client_id: Utf16String,
    pub seq: f64,
    pub fingerprint: String,
}

#[napi]
pub fn office_input_receipt_query(json: String) -> Option<OfficeInputReceiptQuery> {
    receipt_query::paired(&json).map(|query| OfficeInputReceiptQuery {
        client_id: query.client_id.into(),
        seq: query.seq as f64, // The parser bounds this to an exact JavaScript integer.
        fingerprint: query.fingerprint,
    })
}

#[napi]
#[derive(Default)]
pub struct OfficeInputSubject {
    pub(super) subject: InputSubject,
}

#[napi]
impl OfficeInputSubject {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }
}

#[napi(object)]
pub struct OfficeInputIntent {
    pub owner: Option<Utf16String>,
    pub session: Utf16String,
    pub key: Utf16String,
    pub fingerprint: String,
}

impl OfficeInputIntent {
    fn with_subject<'a>(&'a self, subject: &'a OfficeInputSubject) -> InputIntent<'a> {
        InputIntent {
            owner: self.owner.as_deref(),
            session: &self.session,
            key: &self.key,
            subject: &subject.subject,
            fingerprint: &self.fingerprint,
        }
    }
}

#[napi]
pub struct OfficeInputReservation {
    receipts: Arc<Mutex<InputReceipts>>,
    id: InputReceiptId,
    delivery: InputDelivery,
}

#[napi]
impl OfficeInputReservation {
    #[napi]
    pub fn delivery_state(&self) -> String {
        self.delivery.state().to_owned()
    }

    #[napi]
    pub fn admitted(&self) -> bool {
        self.delivery.admitted()
    }

    #[napi]
    pub fn pending(&self) -> bool {
        self.delivery.pending()
    }

    #[napi]
    pub fn attachment_held(&mut self, via_mux: bool, current: bool) -> napi::Result<()> {
        let end = self
            .delivery
            .attachment_held(path(via_mux), current)
            .ok_or_else(|| Error::from_reason("Original attachment input dispatch required"))?;
        self.receipts
            .lock()
            .map_err(unavailable)?
            .close(&self.id, end);
        Ok(())
    }

    #[napi]
    pub fn start(&mut self, via_mux: bool) -> bool {
        self.delivery.start(path(via_mux))
    }

    #[napi]
    pub fn needs_confirmation(&self, via_mux: bool, delivered: bool, typed_unsent: bool) -> bool {
        self.delivery
            .needs_confirmation(path(via_mux), delivered, typed_unsent)
    }

    #[napi]
    pub fn settle(
        &mut self,
        via_mux: bool,
        delivered: bool,
        typed_unsent: bool,
        authorized: bool,
    ) -> napi::Result<String> {
        let outcome = self
            .delivery
            .settle(path(via_mux), delivered, typed_unsent, authorized);
        self.record_effect()?;
        Ok(match outcome {
            Ok(true) => "confirmed",
            Ok(false) => "refused",
            Err(WriteFault::PreviousUncertainty) => "unconfirmed",
            Err(WriteFault::DispatchChanged) => "dispatch-changed",
            Err(WriteFault::AuthorityChanged) => "authority-changed",
        }
        .to_owned())
    }

    #[napi]
    pub fn unconfirmed(&mut self) -> napi::Result<()> {
        self.delivery.unconfirmed();
        self.record_effect()
    }

    #[napi]
    pub fn can_refuse(&self) -> bool {
        self.delivery.can_refuse()
    }

    #[napi]
    pub fn refuse(&mut self, authorized: bool) -> napi::Result<bool> {
        let Some(end) = self.delivery.refuse(authorized) else {
            return Ok(false);
        };
        Ok(self
            .receipts
            .lock()
            .map_err(unavailable)?
            .close(&self.id, end))
    }
}

impl OfficeInputReservation {
    fn record_effect(&self) -> napi::Result<()> {
        if let Some(effect) = self.delivery.effect() {
            self.receipts
                .lock()
                .map_err(unavailable)?
                .record(&self.id, effect);
        }
        Ok(())
    }
}

fn path(via_mux: bool) -> InputPath {
    if via_mux {
        InputPath::Mux
    } else {
        InputPath::Raw
    }
}

#[napi]
pub fn office_plain_terminal_prompt(input: Utf16String) -> bool {
    plain_prompt(&input)
}

#[napi]
pub fn office_terminal_input_fingerprint(
    input: Utf16String,
    raw_input: Option<Utf16String>,
    use_mux: Option<bool>,
    if_idle: bool,
    agent_input: bool,
) -> String {
    reverie_contracts::terminal_api::input_fingerprint(
        &input,
        raw_input.as_deref(),
        use_mux,
        if_idle,
        agent_input,
    )
}

#[napi]
#[derive(Default)]
pub struct OfficeInputAttempt {
    attempt: InputAttempt,
}

#[napi]
impl OfficeInputAttempt {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn continuing(&self) -> bool {
        self.attempt.continuing()
    }

    #[napi]
    pub fn before_effect(&mut self) -> Option<String> {
        self.attempt.before_effect().err().map(attempt_fault)
    }

    #[napi]
    pub fn fail(&mut self) -> bool {
        self.attempt.fail()
    }

    #[napi]
    pub fn finish(&mut self, accepted: bool, admitted: bool) -> Option<String> {
        self.attempt
            .finish(accepted, admitted)
            .err()
            .map(attempt_fault)
    }

    #[napi]
    pub fn finish_typed_unsent(&mut self, admitted: bool) -> Option<String> {
        self.attempt
            .finish_typed_unsent(admitted)
            .err()
            .map(attempt_fault)
    }
}

fn attempt_fault(error: AttemptError) -> String {
    match error {
        AttemptError::Unconfirmed => "unconfirmed",
        AttemptError::AuthorityChanged => "authority-changed",
        AttemptError::Repeated => "repeated",
        AttemptError::Unissued => "unissued",
    }
    .to_owned()
}

#[napi]
pub struct OfficeInputReceipts {
    receipts: Arc<Mutex<InputReceipts>>,
}

#[napi]
impl OfficeInputReceipts {
    #[napi(constructor)]
    pub fn new(per_owner: f64, total: f64) -> napi::Result<Self> {
        Ok(Self {
            receipts: Arc::new(Mutex::new(InputReceipts::new(
                receipt_capacity(per_owner)?,
                receipt_capacity(total)?,
            ))),
        })
    }

    #[napi]
    pub fn lookup(
        &self,
        intent: OfficeInputIntent,
        subject: &OfficeInputSubject,
    ) -> napi::Result<Option<String>> {
        let receipt = self.find(&intent, subject)?;
        Ok(receipt.map(|receipt| {
            match receipt {
                InputReceipt::Pending => "pending",
                InputReceipt::Held => "held",
                InputReceipt::Recorded(InputEffect::Confirmed) => "confirmed",
                InputReceipt::Recorded(InputEffect::Unconfirmed) => "unconfirmed",
                InputReceipt::Recorded(InputEffect::TypedUnsent) => "typed-unsent",
            }
            .to_owned()
        }))
    }

    #[napi]
    pub fn replay(
        &self,
        intent: OfficeInputIntent,
        subject: &OfficeInputSubject,
    ) -> napi::Result<Option<String>> {
        Ok(self.find(&intent, subject)?.map(|receipt| {
            match receipt.replay() {
                InputReplay::Duplicate => "duplicate",
                InputReplay::Pending => "pending",
                InputReplay::TypedUnsent => "typed-unsent",
                InputReplay::Held => "held",
            }
            .to_owned()
        }))
    }

    #[napi]
    pub fn reserve(
        &self,
        intent: OfficeInputIntent,
        subject: &OfficeInputSubject,
    ) -> napi::Result<Option<OfficeInputReservation>> {
        let id = self
            .receipts
            .lock()
            .map_err(unavailable)?
            .reserve(&intent.with_subject(subject));
        Ok(id.map(|id| OfficeInputReservation {
            receipts: Arc::clone(&self.receipts),
            id,
            delivery: InputDelivery::default(),
        }))
    }
}

impl OfficeInputReceipts {
    fn find(
        &self,
        intent: &OfficeInputIntent,
        subject: &OfficeInputSubject,
    ) -> napi::Result<Option<InputReceipt>> {
        Ok(self
            .receipts
            .lock()
            .map_err(unavailable)?
            .lookup(&intent.with_subject(subject)))
    }
}

fn unavailable<T>(_: std::sync::PoisonError<T>) -> Error {
    Error::from_reason("Terminal input receipts are unavailable")
}

fn receipt_capacity(capacity: f64) -> napi::Result<NonZeroUsize> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    let limit = MAX_SAFE_INTEGER.min(usize::MAX as f64);
    if capacity.fract() == 0.0
        && (1.0..=limit).contains(&capacity)
        && let Some(capacity) = NonZeroUsize::new(capacity as usize)
    {
        return Ok(capacity);
    }
    Err(Error::from_reason("Invalid input receipt capacity"))
}
