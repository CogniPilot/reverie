//! Node transport for the live terminal's usage counters.
use napi_derive::napi;
use reverie_core::live_sessions::RegisteredUsage;
use reverie_core::session_usage::{RestoreError, StatusWarning, TokenCounts, Totals};
use std::rc::Rc;

#[napi(object)]
pub struct OfficeUsageTotals {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub total_cost: f64,
}

impl From<Totals> for OfficeUsageTotals {
    fn from(totals: Totals) -> Self {
        Self {
            input_tokens: totals.input_tokens,
            output_tokens: totals.output_tokens,
            total_cost: totals.total_cost,
        }
    }
}

#[napi(object)]
pub struct OfficeUsageUpdate {
    pub updated: bool,
    pub warning: Option<String>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeDailyUsage {
    pub input_tokens: f64,
    pub output_tokens: f64,
}

impl From<TokenCounts> for OfficeDailyUsage {
    fn from(delta: TokenCounts) -> Self {
        Self {
            input_tokens: delta.input_tokens,
            output_tokens: delta.output_tokens,
        }
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeSessionUsage(RegisteredUsage);

/// Opaque registration input. A projection without live telemetry starts at zero.
#[napi]
pub struct OfficeUsageSource(RegisteredUsage);

impl OfficeUsageSource {
    pub(super) fn counters(source: Option<&Self>) -> RegisteredUsage {
        source
            .map(|source| Rc::clone(&source.0))
            .unwrap_or_default()
    }
}

impl OfficeSessionUsage {
    pub(super) fn shared(&self) -> RegisteredUsage {
        Rc::clone(&self.0)
    }
}

#[napi]
impl OfficeSessionUsage {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn source(&self) -> OfficeUsageSource {
        OfficeUsageSource(self.shared())
    }

    #[napi(getter)]
    pub fn totals(&self) -> OfficeUsageTotals {
        self.0.borrow().totals().into()
    }

    #[napi(getter)]
    pub fn total_tokens(&self) -> f64 {
        self.0.borrow().totals().tokens()
    }

    #[napi]
    pub fn pending_daily_delta(&self) -> Option<OfficeDailyUsage> {
        self.0.borrow().daily_delta().map(Into::into)
    }

    #[napi]
    pub fn clear_tokens(&mut self) {
        self.0.borrow_mut().clear_tokens();
    }

    #[napi]
    pub fn observe_transcript(&mut self, input: Option<f64>, output: Option<f64>) {
        self.0.borrow_mut().observe_transcript(input, output);
    }

    #[napi]
    pub fn observe_result_cost(&mut self, cost: f64) {
        self.0.borrow_mut().observe_result_cost(cost);
    }

    #[napi]
    pub fn finish_prompt(&mut self, cost: Option<f64>) -> f64 {
        self.0.borrow_mut().finish_prompt(cost)
    }

    #[napi]
    pub fn observe_status(&mut self, text: String) -> OfficeUsageUpdate {
        match self.0.borrow_mut().observe_status(&text) {
            Ok(updated) => OfficeUsageUpdate {
                updated,
                warning: None,
            },
            Err(warning) => OfficeUsageUpdate {
                updated: false,
                warning: Some(describe_status_warning(warning)),
            },
        }
    }
}

pub(super) fn describe_restore_error(totals: Totals, error: RestoreError) -> String {
    let Totals {
        input_tokens,
        output_tokens,
        total_cost,
    } = totals;
    match error {
        RestoreError::ComponentLimit => {
            format!("token limit exceeded: input={input_tokens}, output={output_tokens}")
        }
        RestoreError::CombinedLimit => {
            format!("combined token limit exceeded: input={input_tokens}, output={output_tokens}")
        }
        RestoreError::InvalidValue => format!(
            "invalid totals: input={input_tokens}, output={output_tokens}, cost={total_cost}"
        ),
    }
}

fn describe_status_warning(warning: StatusWarning) -> String {
    match warning {
        StatusWarning::SuspiciousMillions { tokens } => {
            format!("suspicious million-token count: {tokens}")
        }
        StatusWarning::TokenLimit { tokens } => format!("token count exceeding limit: {tokens}"),
        StatusWarning::Jump { previous, tokens } => {
            format!("suspicious token jump: {previous} -> {tokens}")
        }
    }
}
