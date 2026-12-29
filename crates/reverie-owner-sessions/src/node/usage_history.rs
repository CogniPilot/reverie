//! Transport for the Office's saved usage projections.
use super::session_usage::{OfficeUsageUpdate, describe_restore_error};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::{
    live_sessions::LiveSessions,
    session_usage::{SessionUsage, TokenCounts, Totals},
};
use reverie_store::main_state::usage::{HISTORY_DAYS, UsageError, UsageHistory};

#[napi(object, object_to_js = false)]
pub struct OfficeActiveUsage {
    pub input_tokens: Option<f64>,
    pub output_tokens: Option<f64>,
    pub total_cost: Option<f64>,
}

impl From<OfficeActiveUsage> for Totals {
    fn from(row: OfficeActiveUsage) -> Self {
        Self {
            input_tokens: row.input_tokens.unwrap_or_default(),
            output_tokens: row.output_tokens.unwrap_or_default(),
            total_cost: row.total_cost.unwrap_or_default(),
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeAggregateUsage {
    pub total_input_tokens: f64,
    pub total_output_tokens: f64,
    pub total_cost: f64,
    pub total_sessions_created: f64,
    pub active_sessions_count: u32,
}

fn warning(error: UsageError) -> String {
    match error {
        UsageError::InvalidSession(_) => "invalid session totals",
        UsageError::InvalidHistory => "invalid saved usage counters",
        UsageError::InvalidReading => "invalid usage or counter overflow",
    }
    .into()
}

#[napi]
pub struct OfficeUsageHistory(pub(super) UsageHistory);

fn usage_update(result: Result<bool, UsageError>) -> OfficeUsageUpdate {
    OfficeUsageUpdate {
        updated: matches!(result, Ok(true)),
        warning: result.err().map(warning),
    }
}

impl OfficeUsageHistory {
    pub(super) fn retire_session(
        &mut self,
        id: &[u16],
        session: &mut SessionUsage,
        now: i64,
    ) -> (OfficeUsageUpdate, OfficeUsageUpdate) {
        let (global, daily) = self.0.retire_session(session, id, now);
        (usage_update(global), usage_update(daily))
    }

    pub(super) fn record_live(&mut self, live: &LiveSessions, now: i64) -> OfficeUsageUpdate {
        let (updated, refused) = self.0.record_live(live, now);
        OfficeUsageUpdate {
            updated,
            warning: refused.map(warning),
        }
    }
}

#[napi]
impl OfficeUsageHistory {
    #[napi(constructor)]
    pub fn new(global: String, history: Option<String>) -> napi::Result<Self> {
        UsageHistory::read(&global, history.as_deref())
            .map(Self)
            .map_err(|error| napi::Error::from_reason(warning(error)))
    }

    #[napi]
    pub fn global(&self) -> String {
        self.0.global()
    }

    #[napi]
    pub fn history(&self) -> Option<String> {
        self.0.history()
    }

    #[napi]
    pub fn initialized_history(&mut self, now: i64) -> String {
        self.0.initialized_history(now)
    }

    #[napi(getter)]
    pub fn history_days(&self) -> u32 {
        HISTORY_DAYS as u32
    }

    #[napi]
    pub fn retire(
        &mut self,
        input_tokens: f64,
        output_tokens: f64,
        total_cost: f64,
        now: i64,
    ) -> Option<String> {
        let totals = Totals {
            input_tokens,
            output_tokens,
            total_cost,
        };
        self.0.retire(totals, now).err().map(|error| match error {
            UsageError::InvalidSession(reason) => describe_restore_error(totals, reason),
            other => warning(other),
        })
    }

    #[napi]
    pub fn created(&mut self, now: i64) -> Option<String> {
        self.0.created(now).err().map(warning)
    }

    #[napi]
    pub fn aggregate(&self, active: Vec<OfficeActiveUsage>) -> napi::Result<OfficeAggregateUsage> {
        let active_sessions_count = active.len() as u32;
        let (totals, total_sessions_created) = self
            .0
            .aggregate(active.into_iter().map(Into::into))
            .map_err(|error| napi::Error::from_reason(warning(error)))?;
        Ok(OfficeAggregateUsage {
            total_input_tokens: totals.input_tokens,
            total_output_tokens: totals.output_tokens,
            total_cost: totals.total_cost,
            total_sessions_created,
            active_sessions_count,
        })
    }

    #[napi]
    pub fn record(
        &mut self,
        input_tokens: f64,
        output_tokens: f64,
        now: i64,
        id: Option<Utf16String>,
    ) -> OfficeUsageUpdate {
        let delta = TokenCounts {
            input_tokens,
            output_tokens,
        };
        usage_update(self.0.record(delta, id.as_deref(), now))
    }
}
