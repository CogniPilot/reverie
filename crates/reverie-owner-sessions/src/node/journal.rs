//! Adapt observations from the Office chat reader to native citation policy.
use napi::bindgen_prelude::{Function, Utf16String};
use napi_derive::napi;
use reverie_core::journal_source::{Observation, Verdict};
use reverie_store::employee_journal;

#[napi]
pub fn office_journal_draft(encoded: String) -> Option<String> {
    employee_journal::validate_draft(&encoded)
        .err()
        .map(str::to_owned)
}

#[napi]
pub struct OfficeEmployeeJournal {
    store: Option<employee_journal::Journal>,
}

#[napi]
impl OfficeEmployeeJournal {
    #[napi(factory)]
    pub fn open(file: String) -> napi::Result<Self> {
        let store =
            employee_journal::Journal::open(std::path::Path::new(&file)).map_err(store_error)?;
        Ok(Self { store: Some(store) })
    }

    #[napi]
    pub fn close(&mut self) {
        self.store = None;
    }

    #[napi]
    pub fn save(
        &self,
        wire: String,
        read: Function<'_, String, Option<String>>,
    ) -> napi::Result<String> {
        let request = serde_json::from_str(&wire).map_err(store_error)?;
        let response = self
            .store()?
            .save(request, |room, id| {
                let target = serde_json::to_string(&[room, id])?;
                let message = read
                    .call(target)
                    .map_err(|_| employee_journal::Error::InvalidObservation)?;
                message
                    .as_deref()
                    .map(employee_journal::decode_observation)
                    .transpose()
            })
            .map_err(store_error)?;
        serde_json::to_string(&response).map_err(store_error)
    }

    #[napi]
    pub fn import_legacy(&self, wire: String) -> napi::Result<String> {
        let request = serde_json::from_str(&wire).map_err(store_error)?;
        let response = self.store()?.import_legacy(request).map_err(store_error)?;
        serde_json::to_string(&response).map_err(store_error)
    }

    #[napi]
    pub fn read(&self, wire: String) -> napi::Result<String> {
        let request = serde_json::from_str(&wire).map_err(store_error)?;
        let response = self.store()?.read(request).map_err(store_error)?;
        serde_json::to_string(&response).map_err(store_error)
    }
}

impl OfficeEmployeeJournal {
    fn store(&self) -> napi::Result<&employee_journal::Journal> {
        self.store
            .as_ref()
            .ok_or_else(|| napi::Error::from_reason("The employee journal is closed"))
    }
}

fn store_error(error: impl std::fmt::Display) -> napi::Error {
    napi::Error::from_reason(error.to_string())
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
