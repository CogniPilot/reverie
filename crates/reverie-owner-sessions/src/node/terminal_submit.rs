//! Adapter for the paired Office's timers and terminal callbacks.
use super::terminal_composer::{decode, read_evidence};
use napi::bindgen_prelude::{Either, Utf16String};
use napi_derive::napi;
use reverie_core::terminal_composer::{
    MAX_PROMPT_UNITS, PromptEvidence,
    verification::{Decision, Outcome, RETRY_DELAYS_MS, SubmitCheck},
};
use std::time::Duration;

#[napi]
pub struct OfficeSubmitCheck {
    check: SubmitCheck,
    prompt: Option<String>,
    from_empty_composer: bool,
}

#[napi(object)]
pub struct OfficeSubmitRetry {
    pub log: String,
}

#[napi(object)]
pub struct OfficeSubmitFinish {
    pub outcome: String,
    pub log: Option<String>,
}

#[napi]
impl OfficeSubmitCheck {
    #[napi(constructor)]
    pub fn new(
        prompt: Utf16String,
        from_empty_composer: bool,
        delays_ms: Option<Vec<u32>>,
    ) -> Self {
        Self {
            check: SubmitCheck::new(delays_ms),
            prompt: decode(&prompt, MAX_PROMPT_UNITS),
            from_empty_composer,
        }
    }

    #[napi]
    pub fn next_delay_ms(&mut self) -> Option<u32> {
        self.check.next_delay_ms()
    }

    #[napi]
    pub fn observe(
        &mut self,
        screen: Option<Utf16String>,
        glyph: Utf16String,
    ) -> Option<Either<OfficeSubmitRetry, OfficeSubmitFinish>> {
        let evidence = screen.map_or(PromptEvidence::Unverified, |screen| {
            read_evidence(
                &screen,
                self.prompt.as_deref(),
                &glyph,
                self.from_empty_composer,
            )
        });
        self.check.observe(evidence).map(|decision| match decision {
            Decision::Retry {
                attempt,
                limit,
                elapsed,
            } => Either::A(OfficeSubmitRetry {
                log: format!(
                    "prompt still in the composer after {}s, re-sending Enter ({attempt}/{limit})",
                    rounded_seconds(elapsed)
                ),
            }),
            Decision::Finish { outcome, elapsed } => Either::B(finish(outcome, elapsed)),
        })
    }

    #[napi]
    pub fn begin_enter(&mut self) -> bool {
        self.check.begin_enter()
    }

    #[napi]
    pub fn enter_finished(&mut self) {
        self.check.enter_finished();
    }

    #[napi]
    pub fn cancel(&mut self) -> bool {
        self.check.cancel()
    }
}

fn finish(outcome: Outcome, elapsed: Duration) -> OfficeSubmitFinish {
    let label = match outcome {
        Outcome::Submitted => "submitted",
        Outcome::Stranded => "stranded",
        Outcome::Unverified => "unverified",
    };
    let log = (outcome == Outcome::Stranded).then(|| {
        format!(
            "prompt still in the composer after {}s; giving up, it needs a person",
            rounded_seconds(elapsed)
        )
    });
    OfficeSubmitFinish {
        outcome: label.into(),
        log,
    }
}

fn rounded_seconds(elapsed: Duration) -> u64 {
    elapsed
        .as_secs()
        .saturating_add(u64::from(elapsed.subsec_millis() >= 500))
}

#[napi]
pub fn office_submit_verification_delays() -> Vec<u32> {
    RETRY_DELAYS_MS.to_vec()
}
