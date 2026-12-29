//! Lifetime counters and UTC usage history in the existing main-state document.
//! Preserve unknown fields and property order, even in a row being updated.
use super::wire;
use chrono::DateTime;
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::session_usage::{RestoreError, SessionUsage, TokenCounts, Totals};
use std::collections::HashSet;

pub const HISTORY_DAYS: usize = 30;
const MAX_DELTA: f64 = 1_000_000.0;
const MAX_COUNT: f64 = 9_007_199_254_740_991.0;

#[derive(Debug, PartialEq)]
pub enum UsageError {
    InvalidSession(RestoreError),
    InvalidHistory,
    InvalidReading,
}

type Result<T> = std::result::Result<T, UsageError>;

/// The raw document remains readable when a legacy counter is malformed.
/// A mutation must first construct all of its checked replacement values.
pub struct UsageHistory {
    global: Value,
    history: Option<Value>,
    day: String,
    contributors: HashSet<Vec<u16>>,
}

fn number(row: &Object, key: &str) -> Result<f64> {
    match row.get(key) {
        Some(Value::Number(value)) if value.is_finite() => Ok(*value),
        _ => Err(UsageError::InvalidHistory),
    }
}

fn count(row: &Object, key: &str) -> Result<f64> {
    let value = number(row, key)?;
    if (0.0..=MAX_COUNT).contains(&value) && value.fract() == 0.0 {
        Ok(value)
    } else {
        Err(UsageError::InvalidHistory)
    }
}

fn lifetime(row: &Object) -> Result<Totals> {
    Ok(Totals {
        input_tokens: number(row, "totalInputTokens")?,
        output_tokens: number(row, "totalOutputTokens")?,
        total_cost: number(row, "totalCost")?,
    })
}

fn combine(a: Totals, b: Totals) -> Result<Totals> {
    fn add(a: f64, b: f64) -> Result<f64> {
        let sum = a + b;
        if a >= 0.0 && b >= 0.0 && sum.is_finite() {
            Ok(sum)
        } else {
            Err(UsageError::InvalidReading)
        }
    }
    Ok(Totals {
        input_tokens: add(a.input_tokens, b.input_tokens)?,
        output_tokens: add(a.output_tokens, b.output_tokens)?,
        total_cost: add(a.total_cost, b.total_cost)?,
    })
}

impl UsageHistory {
    pub fn read(global: &str, history: Option<&str>) -> Result<Self> {
        let parse = |text: &str| js_json::parse(text, 128).map_err(|_| UsageError::InvalidHistory);
        Ok(Self::from_values(
            parse(global)?,
            history.map(parse).transpose()?,
        ))
    }

    pub(super) fn from_values(global: Value, history: Option<Value>) -> Self {
        Self {
            global,
            history,
            day: String::new(),
            contributors: HashSet::new(),
        }
    }

    pub fn global(&self) -> String {
        wire(&self.global)
    }

    pub fn history(&self) -> Option<String> {
        self.history.as_ref().map(wire)
    }

    fn daily(&mut self, now: i64) -> &mut Value {
        self.history.get_or_insert_with(|| {
            let mut value = Object::default();
            value.set("daily", Value::Array(Vec::new()));
            value.set("lastUpdated", Value::Number(now as f64));
            Value::Object(value)
        })
    }

    pub fn initialized_history(&mut self, now: i64) -> String {
        wire(self.daily(now))
    }

    pub fn retire(&mut self, totals: Totals, now: i64) -> Result<()> {
        totals
            .validate_components()
            .map_err(UsageError::InvalidSession)?;
        let Value::Object(row) = &mut self.global else {
            return Err(UsageError::InvalidHistory);
        };
        let sum = combine(lifetime(row)?, totals)?;
        row.set("totalInputTokens", Value::Number(sum.input_tokens));
        row.set("totalOutputTokens", Value::Number(sum.output_tokens));
        row.set("totalCost", Value::Number(sum.total_cost));
        row.set("lastUpdatedAt", Value::Number(now as f64));
        Ok(())
    }

    /// The observed session and the accumulator are both held for the entire
    /// publication. A rejected reading leaves the live daily baseline intact.
    pub fn record_session(
        &mut self,
        session: &mut SessionUsage,
        id: &[u16],
        now: i64,
    ) -> Result<bool> {
        let Some(delta) = session.daily_delta() else {
            return Ok(false);
        };
        let updated = self.record(delta, Some(id), now)?;
        if updated {
            session.seed_daily_baseline();
        }
        Ok(updated)
    }

    /// Use a single UTC instant for the entire registry. An invalid reading
    /// must not suppress valid sessions in the same sample.
    pub fn record_live(
        &mut self,
        live: &reverie_core::live_sessions::LiveSessions,
        now: i64,
    ) -> (bool, Option<UsageError>) {
        let mut updated = false;
        let mut refused = None;
        live.visit_usage(|id, session| match self.record_session(session, id, now) {
            Ok(changed) => updated |= changed,
            Err(error) => {
                refused.get_or_insert(error);
            }
        });
        (updated, refused)
    }

    /// Settle the final live counters inside the original registration's retirement.
    /// A malformed legacy aggregate must not block deletion or suppress the other
    /// independent statistic. Report both decisions to the caller.
    pub fn retire_session(
        &mut self,
        session: &mut SessionUsage,
        id: &[u16],
        now: i64,
    ) -> (Result<bool>, Result<bool>) {
        let totals = session.totals();
        if totals == Totals::default() {
            return (Ok(false), Ok(false));
        }
        let lifetime = self.retire(totals, now).map(|()| true);
        let daily = self.record_session(session, id, now);
        (lifetime, daily)
    }

    pub fn created(&mut self, now: i64) -> Result<()> {
        let Value::Object(row) = &mut self.global else {
            return Err(UsageError::InvalidHistory);
        };
        let next = count(row, "totalSessionsCreated")? + 1.0;
        if next > MAX_COUNT {
            return Err(UsageError::InvalidHistory);
        }
        row.set("totalSessionsCreated", Value::Number(next));
        row.set("lastUpdatedAt", Value::Number(now as f64));
        Ok(())
    }

    pub fn aggregate(&self, mut active: impl Iterator<Item = Totals>) -> Result<(Totals, f64)> {
        let Value::Object(row) = &self.global else {
            return Err(UsageError::InvalidHistory);
        };
        let sum = active.try_fold(Totals::default(), combine)?;
        Ok((
            combine(lifetime(row)?, sum)?,
            count(row, "totalSessionsCreated")?,
        ))
    }

    /// A session may correct one component downwards while the other increases.
    pub fn record(&mut self, delta: TokenCounts, id: Option<&[u16]>, now: i64) -> Result<bool> {
        if [delta.input_tokens, delta.output_tokens]
            .into_iter()
            .any(|v| !v.is_finite() || v.abs() > MAX_DELTA)
        {
            return Err(UsageError::InvalidReading);
        }
        if delta.input_tokens <= 0.0 && delta.output_tokens <= 0.0 {
            return Ok(false);
        }
        let today = DateTime::from_timestamp_millis(now)
            .ok_or(UsageError::InvalidReading)?
            .date_naive()
            .to_string();
        self.daily(now);
        let Some(Value::Object(history)) = &mut self.history else {
            return Err(UsageError::InvalidHistory);
        };
        let Some(Value::Array(rows)) = history.get_mut("daily") else {
            return Err(UsageError::InvalidHistory);
        };
        let date = Value::String(today.encode_utf16().collect());
        let position = rows.iter().position(|value| {
            matches!(value,
            Value::Object(row) if row.get("date") == Some(&date))
        });
        let entry = DailyEntry::updated(position.map(|index| &rows[index]), date, delta)?;
        if today != self.day {
            self.contributors.clear();
            self.day = today;
        }
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            self.contributors.insert(id.to_vec());
        }
        // The on-disk schema stores a count without identities. A restart must
        // retain that lower bound without counting returning sessions twice.
        let row = entry.finish(self.contributors.len());
        if let Some(index) = position {
            rows.remove(index);
        }
        rows.insert(0, row);
        rows.truncate(HISTORY_DAYS);
        history.set("lastUpdated", Value::Number(now as f64));
        Ok(true)
    }
}

struct DailyEntry {
    row: Object,
    sessions: f64,
}

impl DailyEntry {
    fn updated(previous: Option<&Value>, date: Value, delta: TokenCounts) -> Result<Self> {
        let (mut row, input, output, sessions) = match previous {
            Some(Value::Object(row)) => (
                row.clone(),
                number(row, "inputTokens")?,
                number(row, "outputTokens")?,
                count(row, "sessions")?,
            ),
            None => (Object::default(), 0.0, 0.0, 0.0),
            _ => return Err(UsageError::InvalidHistory),
        };
        let input = input + delta.input_tokens;
        let output = output + delta.output_tokens;
        let estimated = input / 1_000_000.0 * 15.0 + output / 1_000_000.0 * 75.0;
        if ![input, output, estimated].into_iter().all(f64::is_finite) {
            return Err(UsageError::InvalidReading);
        }
        row.set("date", date);
        row.set("inputTokens", Value::Number(input));
        row.set("outputTokens", Value::Number(output));
        row.set("estimatedCost", Value::Number(estimated));
        Ok(Self { row, sessions })
    }

    fn finish(mut self, observed: usize) -> Value {
        self.row.set(
            "sessions",
            Value::Number(self.sessions.max(observed as f64)),
        );
        Value::Object(self.row)
    }
}

#[cfg(test)]
mod tests;
