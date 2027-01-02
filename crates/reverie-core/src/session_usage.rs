//! Live token accounting for one session, separate from the lifetime totals.
use regex_lite::Regex;
use std::sync::LazyLock;

const MAX_SESSION_TOKENS: f64 = 500_000.0;
const MAX_READING_DELTA: f64 = 100_000.0;

// JavaScript's status-line pattern used ASCII digits and ECMAScript whitespace.
static STATUS_TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"([0-9]+(?:\.[0-9]+)?)[\t-\r \u{00A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]*",
        r"([kKmM])?[\t-\r \u{00A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]*tokens"
    ))
    .expect("fixed terminal token pattern")
});

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub total_cost: f64,
}

impl Totals {
    pub fn tokens(&self) -> f64 {
        self.input_tokens + self.output_tokens
    }

    /// Lifetime accounting historically limits each counter independently.
    pub fn validate_components(&self) -> Result<(), RestoreError> {
        if self.input_tokens > MAX_SESSION_TOKENS || self.output_tokens > MAX_SESSION_TOKENS {
            return Err(RestoreError::ComponentLimit);
        }
        if [self.input_tokens, self.output_tokens, self.total_cost]
            .into_iter()
            .any(|value| !value.is_finite() || value < 0.0)
        {
            return Err(RestoreError::InvalidValue);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreError {
    ComponentLimit,
    CombinedLimit,
    InvalidValue,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StatusWarning {
    SuspiciousMillions { tokens: f64 },
    TokenLimit { tokens: f64 },
    Jump { previous: f64, tokens: f64 },
}

impl StatusWarning {
    pub fn message(self) -> String {
        match self {
            Self::SuspiciousMillions { tokens } => {
                format!("suspicious million-token count: {tokens}")
            }
            Self::TokenLimit { tokens } => format!("token count exceeding limit: {tokens}"),
            Self::Jump { previous, tokens } => {
                format!("suspicious token jump: {previous} -> {tokens}")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TokenCounts {
    pub input_tokens: f64,
    pub output_tokens: f64,
}

impl From<Totals> for TokenCounts {
    fn from(totals: Totals) -> Self {
        Self {
            input_tokens: totals.input_tokens,
            output_tokens: totals.output_tokens,
        }
    }
}

#[derive(Default)]
pub struct SessionUsage {
    totals: Totals,
    recorded: TokenCounts,
}

impl SessionUsage {
    pub fn totals(&self) -> Totals {
        self.totals
    }

    pub fn restore(&mut self, totals: Totals) -> Result<(), RestoreError> {
        totals.validate_components()?;
        if totals.tokens() > MAX_SESSION_TOKENS {
            return Err(RestoreError::CombinedLimit);
        }
        self.totals = totals;
        Ok(())
    }

    /// Recovered totals belong to the saved session history.
    pub fn seed_daily_baseline(&mut self) {
        self.recorded = self.totals.into();
    }

    /// Inspect an unrecorded delta without advancing the baseline on a rejected save.
    pub fn daily_delta(&self) -> Option<TokenCounts> {
        let current: TokenCounts = self.totals.into();
        let delta = TokenCounts {
            input_tokens: current.input_tokens - self.recorded.input_tokens,
            output_tokens: current.output_tokens - self.recorded.output_tokens,
        };
        if delta.input_tokens > 0.0 || delta.output_tokens > 0.0 {
            return Some(delta);
        }
        None
    }

    pub fn take_daily_delta(&mut self) -> Option<TokenCounts> {
        let delta = self.daily_delta()?;
        self.seed_daily_baseline();
        Some(delta)
    }

    pub fn clear_tokens(&mut self) {
        self.totals.input_tokens = 0.0;
        self.totals.output_tokens = 0.0;
    }

    pub fn observe_transcript(&mut self, input: Option<f64>, output: Option<f64>) {
        self.totals.input_tokens += accepted_delta(input);
        self.totals.output_tokens += accepted_delta(output);
    }

    pub fn observe_result_cost(&mut self, cost: f64) {
        if cost.is_finite() && cost > 0.0 {
            self.totals.total_cost = cost;
        }
    }

    pub fn finish_prompt(&mut self, cost: Option<f64>) -> f64 {
        let Some(cost) = cost else { return 0.0 };
        let next = self.totals.total_cost + cost;
        if next.is_finite() && next >= 0.0 {
            self.totals.total_cost = next;
            cost
        } else {
            0.0
        }
    }

    /// Observe the first displayed count, using the existing split for an estimated delta.
    pub fn observe_status(&mut self, text: &str) -> Result<bool, StatusWarning> {
        let Some(tokens) = status_tokens(text)? else {
            return Ok(false);
        };
        let previous = self.totals.tokens();
        let delta = tokens - previous;
        if delta <= 0.0 {
            return Ok(false);
        }
        if delta > MAX_READING_DELTA {
            return Err(StatusWarning::Jump { previous, tokens });
        }
        self.totals.input_tokens += (delta * 0.6).round();
        self.totals.output_tokens += (delta * 0.4).round();
        Ok(true)
    }
}

fn accepted_delta(value: Option<f64>) -> f64 {
    value
        .filter(|delta| *delta > 0.0 && *delta <= MAX_READING_DELTA)
        .unwrap_or(0.0)
}

fn status_tokens(text: &str) -> Result<Option<f64>, StatusWarning> {
    let Some(parts) = STATUS_TOKENS.captures(text) else {
        return Ok(None);
    };
    let Ok(number) = parts[1].parse::<f64>() else {
        return Ok(None);
    };
    let tokens = match parts.get(2).map(|suffix| suffix.as_str()) {
        Some("k" | "K") => number * 1_000.0,
        Some("m" | "M") if number > 0.5 => {
            return Err(StatusWarning::SuspiciousMillions {
                tokens: number * 1_000_000.0,
            });
        }
        Some("m" | "M") => number * 1_000_000.0,
        _ => number,
    };
    if tokens > MAX_SESSION_TOKENS {
        return Err(StatusWarning::TokenLimit { tokens });
    }
    Ok(Some(tokens))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_rejects_invalid_readings_without_replacing_the_original() {
        let mut usage = SessionUsage::default();
        let saved = Totals {
            input_tokens: 380_000.0,
            output_tokens: 120_000.0,
            total_cost: 0.125,
        };
        assert_eq!(usage.restore(saved), Ok(()));
        for (invalid, expected) in [
            (
                Totals {
                    output_tokens: 120_001.0,
                    ..saved
                },
                RestoreError::CombinedLimit,
            ),
            (
                Totals {
                    input_tokens: 500_001.0,
                    ..saved
                },
                RestoreError::ComponentLimit,
            ),
            (
                Totals {
                    total_cost: -1.0,
                    ..saved
                },
                RestoreError::InvalidValue,
            ),
            (
                Totals {
                    output_tokens: f64::NAN,
                    ..saved
                },
                RestoreError::InvalidValue,
            ),
        ] {
            assert_eq!(usage.restore(invalid), Err(expected));
            assert_eq!(usage.totals(), saved);
        }
        // Deletion has always allowed the same individual counts in the lifetime totals.
        assert!(
            Totals {
                output_tokens: 200_000.0,
                ..saved
            }
            .validate_components()
            .is_ok()
        );
    }

    #[test]
    fn invalid_observations_cannot_poison_the_live_cost() {
        let mut usage = SessionUsage::default();
        usage.observe_result_cost(1.0);
        usage.observe_result_cost(-1.0);
        assert_eq!(usage.finish_prompt(Some(-2.0)), 0.0);
        assert_eq!(usage.totals().total_cost, 1.0);
        usage.observe_result_cost(f64::MAX);
        assert_eq!(usage.finish_prompt(Some(f64::MAX)), 0.0);
        assert_eq!(usage.totals().total_cost, f64::MAX);
    }

    #[test]
    fn transcript_deltas_are_independent_and_confirmed_clear_keeps_cost() {
        let mut usage = SessionUsage::default();
        usage.observe_transcript(Some(30.0), Some(101_000.0));
        usage.observe_transcript(Some(-1.0), Some(7.0));
        usage.observe_result_cost(0.25);
        usage.observe_result_cost(0.0);
        assert_eq!(usage.finish_prompt(Some(0.25)), 0.25);
        assert_eq!(
            usage.totals(),
            Totals {
                input_tokens: 30.0,
                output_tokens: 7.0,
                total_cost: 0.5
            }
        );
        usage.clear_tokens();
        assert_eq!(
            usage.totals(),
            Totals {
                total_cost: 0.5,
                ..Totals::default()
            }
        );
    }

    #[test]
    fn daily_sampling_uses_one_session_and_advances_both_counters_once() {
        let mut usage = SessionUsage::default();
        usage.observe_transcript(Some(8.0), Some(6.0));
        usage.seed_daily_baseline();
        assert_eq!(usage.take_daily_delta(), None);
        usage.observe_transcript(Some(2.0), Some(4.0));
        assert_eq!(
            usage.take_daily_delta(),
            Some(TokenCounts {
                input_tokens: 2.0,
                output_tokens: 4.0,
            })
        );
        assert_eq!(usage.take_daily_delta(), None);

        // Preserve the existing daily accounting when the two components reset
        // and then cross their previously recorded counts at different times.
        usage.clear_tokens();
        assert_eq!(usage.take_daily_delta(), None);
        usage.observe_transcript(Some(12.0), Some(8.0));
        assert_eq!(
            usage.take_daily_delta(),
            Some(TokenCounts {
                input_tokens: 2.0,
                output_tokens: -2.0,
            })
        );
        assert_eq!(usage.take_daily_delta(), None);
    }

    #[test]
    fn status_count_uses_first_match_whitespace_and_the_original_delta_split() {
        let mut usage = SessionUsage::default();
        assert_eq!(usage.observe_status("waiting"), Ok(false));
        assert_eq!(
            usage.observe_status("Used 123.4\u{feff} tokens and 5K tokens"),
            Ok(true)
        );
        assert_eq!(
            usage.totals(),
            Totals {
                input_tokens: 74.0,
                output_tokens: 49.0,
                total_cost: 0.0
            }
        );
        assert_eq!(usage.observe_status("120 tokens"), Ok(false));
        assert_eq!(usage.observe_status("1.2K tokens"), Ok(true));
        assert_eq!(usage.totals().tokens(), 1_200.0);
        assert_eq!(
            usage.observe_status("110k tokens"),
            Err(StatusWarning::Jump {
                previous: 1_200.0,
                tokens: 110_000.0
            })
        );
        assert_eq!(
            usage.observe_status("501k tokens"),
            Err(StatusWarning::TokenLimit { tokens: 501_000.0 })
        );
        assert_eq!(
            usage.observe_status("0.6M tokens"),
            Err(StatusWarning::SuspiciousMillions { tokens: 600_000.0 })
        );
        assert_eq!(usage.totals().tokens(), 1_200.0);
    }
}
