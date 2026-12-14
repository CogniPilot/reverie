//! Adapt observations from the Office chat reader to native citation policy.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::journal_intent;
use reverie_core::journal_source::{Observation, Verdict};
use reverie_store::employee_journal;

#[napi]
pub fn office_journal_draft(encoded: String) -> Option<String> {
    employee_journal::validate_draft(&encoded)
        .err()
        .map(str::to_owned)
}

#[napi(object)]
pub struct OfficeJournalPayload {
    pub text: String,
    pub sha256: String,
    pub private_index: String,
    pub project_index: String,
}

#[napi]
pub fn office_journal_payload(encoded: String) -> napi::Result<OfficeJournalPayload> {
    let payload = employee_journal::encode_payload(&encoded)
        .ok_or_else(|| napi::Error::from_reason("Invalid journal payload"))?;
    Ok(OfficeJournalPayload {
        text: payload.text,
        sha256: payload.sha256,
        private_index: payload.private_index,
        project_index: payload.project_index,
    })
}

#[napi]
pub fn office_journal_project_index(encoded: String) -> napi::Result<String> {
    employee_journal::index_text(&encoded, false)
        .ok_or_else(|| napi::Error::from_reason("Invalid journal index payload"))
}

#[napi(object)]
pub struct OfficeJournalTurn {
    pub gate: String,
    pub read_only: bool,
    pub asks_to_remember: bool,
}

#[napi]
pub fn office_journal_turn(
    text: Option<Utf16String>,
    from_self: bool,
    has_reason: bool,
) -> OfficeJournalTurn {
    let (gate, intent) = journal_intent::evaluate(text.as_deref(), from_self, has_reason);
    OfficeJournalTurn {
        gate: gate.name().into(),
        read_only: intent.is_some_and(|turn| turn.read_only),
        asks_to_remember: intent.is_some_and(|turn| turn.asks_to_remember),
    }
}

#[napi(object)]
pub struct OfficeJournalSource {
    pub quote: Option<Utf16String>,
    pub message: Option<Utf16String>,
    pub at: Option<f64>,
}

#[napi(object)]
pub struct OfficeJournalCheck {
    pub status: String,
    pub detail: String,
    pub quote: Option<String>,
    pub quote_withheld: Option<bool>,
}

#[napi(object)]
pub struct OfficeJournalReview {
    pub sources: Vec<OfficeJournalCheck>,
    pub window_failure: Option<u32>,
    pub quote_failure: Option<u32>,
}

#[napi]
pub fn office_journal_sources(
    sources: Vec<OfficeJournalSource>,
    read: bool,
    turn_at: Option<f64>,
    shared_with_another: bool,
) -> napi::Result<OfficeJournalReview> {
    if sources.len() > 4 {
        return Err(napi::Error::from_reason("Journal source limit"));
    }
    let mut review = OfficeJournalReview {
        sources: Vec::with_capacity(sources.len()),
        window_failure: None,
        quote_failure: None,
    };
    for (index, source) in (0_u32..).zip(sources) {
        let verdict = source.observation(read, turn_at).assess();
        if verdict.window_failure() {
            review.window_failure.get_or_insert(index);
        }
        if verdict == Verdict::Mismatch {
            review.quote_failure.get_or_insert(index);
        }
        review.sources.push(check(
            verdict,
            verdict.withhold(shared_with_another, source.quote.is_some()),
        ));
    }
    Ok(review)
}

impl OfficeJournalSource {
    fn observation(&self, read: bool, turn_at: Option<f64>) -> Observation<'_> {
        if !read {
            return Observation::Unchecked;
        }
        let Some(quote) = self.quote.as_ref() else {
            return Observation::Reference;
        };
        match (&self.message, self.at) {
            (Some(text), Some(at)) => Observation::Message {
                text,
                quote,
                at,
                turn_at,
            },
            _ => Observation::Unavailable,
        }
    }
}

fn check(verdict: Verdict, withhold: bool) -> OfficeJournalCheck {
    let detail = verdict.detail();
    let detail = if withhold {
        format!("{detail}; the author's quote is withheld because you cannot confirm it")
    } else {
        detail.to_owned()
    };
    OfficeJournalCheck {
        status: verdict.status().into(),
        detail,
        quote: withhold.then(String::new),
        quote_withheld: withhold.then_some(true),
    }
}
