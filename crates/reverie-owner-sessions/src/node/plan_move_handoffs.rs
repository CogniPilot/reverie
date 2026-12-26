use napi::{
    Error, Status,
    bindgen_prelude::{Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_host::plan_owed_handoff::{self, Effect, Evidence, Request};
use reverie_store::plan_move_handoffs::{self, Candidate, HandoffStore, Outstanding};
use std::{path::Path, sync::Arc};

#[napi(object, object_to_js = false)]
pub struct OfficeOwedCandidate {
    pub move_id: String,
    pub employee_id: String,
    pub session_id: String,
    pub text: Utf16String,
    pub typed: bool,
    pub closed_at: f64,
}

impl TryFrom<OfficeOwedCandidate> for Candidate {
    type Error = Error;

    fn try_from(wire: OfficeOwedCandidate) -> napi::Result<Self> {
        Ok(Self {
            move_id: wire.move_id,
            employee_id: wire.employee_id,
            session_id: wire.session_id,
            text: wire.text.to_vec(),
            typed: wire.typed,
            closed_at: exact_time(wire.closed_at).ok_or_else(invalid_time)?,
        })
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeOwedState {
    pub move_id: String,
    pub state: &'static str,
}

#[napi(object, object_from_js = false)]
pub struct OfficeOwedEffect {
    pub kind: &'static str,
    pub text: Option<Utf16String>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeOwedReply {
    pub kind: String,
    pub at: Option<f64>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeOwedRequest {
    pub move_id: String,
    pub employee_id: String,
    pub session_id: String,
    pub now: f64,
}

#[napi(object, object_from_js = false)]
pub struct OfficeOwedResult {
    pub outcome: &'static str,
    pub detail: String,
}

type Effects =
    ThreadsafeFunction<OfficeOwedEffect, Promise<OfficeOwedReply>, OfficeOwedEffect, Status, false>;

#[napi]
pub fn office_plan_move_handoff_digest(text: Utf16String) -> String {
    plan_move_handoffs::submission_digest(&text)
}

#[napi]
pub struct OfficePlanMoveHandoffs(HandoffStore);

#[napi]
impl OfficePlanMoveHandoffs {
    #[napi(constructor)]
    pub fn new(file: String) -> napi::Result<Self> {
        HandoffStore::new(Path::new(&file))
            .map(Self)
            .map_err(|_| Error::from_reason("The handoff record cannot be opened"))
    }

    #[napi]
    pub fn initialize(&self, now: f64) {
        let _ = self.0.read(|| exact_time(now));
    }

    #[napi]
    pub fn owed(
        &self,
        candidates: Vec<OfficeOwedCandidate>,
        employee: String,
        session: String,
        now: f64,
    ) -> napi::Result<Option<OfficeOwedState>> {
        let candidates = candidates
            .into_iter()
            .map(Candidate::try_from)
            .collect::<napi::Result<_>>()?;
        Ok(self
            .0
            .outstanding(candidates, &employee, &session, || exact_time(now))
            .map(|state| match state {
                Outstanding::Owed(candidate) => OfficeOwedState {
                    move_id: candidate.move_id,
                    state: "owed",
                },
                Outstanding::Unconfirmed(move_id) => OfficeOwedState {
                    move_id,
                    state: "unconfirmed",
                },
            }))
    }

    #[napi]
    pub async fn deliver(
        &self,
        candidates: Vec<OfficeOwedCandidate>,
        request: OfficeOwedRequest,
        effects: Effects,
    ) -> napi::Result<OfficeOwedResult> {
        let candidates = candidates
            .into_iter()
            .map(Candidate::try_from)
            .collect::<napi::Result<_>>()?;
        let request = Request {
            move_id: request.move_id,
            employee_id: request.employee_id,
            session_id: request.session_id,
            now: exact_time(request.now).ok_or_else(invalid_time)?,
        };
        let effects = Arc::new(effects);
        let result = plan_owed_handoff::deliver(&self.0, candidates, request, |effect| {
            let effects = effects.clone();
            async move { installed(&effects, effect).await }
        })
        .await;
        let (outcome, detail) = result.response();
        Ok(OfficeOwedResult { outcome, detail })
    }
}

async fn installed(effects: &Effects, effect: Effect) -> napi::Result<Evidence> {
    let action = match effect {
        Effect::Prepare => OfficeOwedEffect {
            kind: "prepare",
            text: None,
        },
        Effect::Submit(text) => OfficeOwedEffect {
            kind: "submit",
            text: Some(text.into()),
        },
    };
    let reply = effects.call_async_catch(action).await?.await?;
    match (reply.kind.as_str(), reply.at.and_then(exact_time)) {
        ("missing", None) => Ok(Evidence::MissingTerminal),
        ("busy", None) => Ok(Evidence::Busy),
        ("ready", Some(at)) => Ok(Evidence::Ready(at)),
        ("submitted", Some(at)) => Ok(Evidence::Submitted(at)),
        ("unconfirmed", None) => Ok(Evidence::Unconfirmed),
        _ => Err(Error::from_reason("Invalid owed handoff evidence")),
    }
}

fn exact_time(n: f64) -> Option<u64> {
    ((0.0..=9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0).then_some(n as u64)
}

fn invalid_time() -> Error {
    Error::from_reason("Invalid plan handoff timestamp")
}
