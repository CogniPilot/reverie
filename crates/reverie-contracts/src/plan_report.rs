//! Account selection and human-readable reporting for a scoped Plans snapshot.
use jiff::{Timestamp, tz::TimeZone};
use reverie_time_zone::load_zone;
use serde::{Deserialize, Serialize};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const HOUR_MS: f64 = 3_600_000.0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    accounts: Vec<Account>,
    time_zone: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    id: String,
    label: String,
    provider: String,
    signed_in: bool,
    status: Option<String>,
    pace: Pace,
    banked_resets: Option<BankedResets>,
    sessions: Vec<Session>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pace {
    five_hour: Option<f64>,
    weekly: Option<f64>,
    week_reset: Option<f64>,
    burn_per_hour: Option<f64>,
    burn_basis: Option<String>,
    remaining_pct: Option<f64>,
    sustainable_pct_per_hour: Option<f64>,
    runs_out_at: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BankedResets {
    available_count: f64,
    earliest_expires_at: Option<f64>,
}

#[derive(Deserialize)]
struct Session {
    name: String,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Report {
    List { text: String },
    Selected { index: usize, text: String },
    Missing { text: String },
    Ambiguous { text: String },
}

fn quote(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let mut out = String::from("\"");
    for c in chars.by_ref().take(limit) {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\'' => out.push(c),
            '\u{201c}'..='\u{201f}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{2033}'
            | '\u{301d}'..='\u{301f}'
            | '\u{ff02}' => out.extend(c.escape_unicode()),
            _ if c != ' ' && c.is_whitespace() => out.extend(c.escape_unicode()),
            _ => out.extend(c.escape_debug()),
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    out.push('"');
    out
}

fn date(at: Option<f64>, zone: &TimeZone) -> String {
    at.and_then(|ms| Timestamp::from_millisecond(ms as i64).ok())
        .map_or_else(
            || "-".into(),
            |stamp| {
                stamp
                    .to_zoned(zone.clone())
                    .strftime("%a %-d %b %H:%M %Z")
                    .to_string()
            },
        )
}

fn pct(value: Option<f64>) -> String {
    value.map_or_else(|| "-".into(), |n| format!("{}%", (n + 0.5).floor()))
}

fn hours(ms: f64) -> f64 {
    (ms / HOUR_MS).round().max(0.0)
}

impl Account {
    fn state(&self, zone: &TimeZone) -> String {
        if !self.signed_in {
            if self.status.as_deref() == Some("unavailable") {
                return "usage unavailable".into();
            }
            return "signed out".into();
        }
        let p = &self.pace;
        if p.runs_out_at.is_some_and(|at| at != 0.0) {
            let average = if p.burn_basis.as_deref() == Some("average") {
                " (at the weekly average)"
            } else {
                ""
            };
            return format!("runs out {}{average}", date(p.runs_out_at, zone));
        }
        if p.burn_basis.is_some() {
            "on pace"
        } else {
            "pace: not enough data"
        }
        .into()
    }

    fn burn_line(&self) -> String {
        let p = &self.pace;
        let burn = p.burn_per_hour.map_or_else(
            || "burn: not enough data (needs 1 h of readings)".into(),
            |rate| format!("burn {rate}%/h"),
        );
        let left = p
            .remaining_pct
            .zip(p.sustainable_pct_per_hour)
            .map_or_else(String::new, |(pct, rate)| {
                format!(", {pct}% left = {rate}%/h to the reset")
            });
        format!("  {burn}{left}")
    }

    fn lines(&self, zone: &TimeZone) -> Vec<String> {
        let p = &self.pace;
        let provider = match self.provider.as_str() {
            "anthropic" | "openai" => self.provider.clone(),
            other => quote(other, 40),
        };
        let mut lines = vec![
            format!(
                "{}  ({provider})  {}",
                quote(&self.label, 80),
                self.state(zone)
            ),
            format!(
                "  week {}  5-hour {}  resets {}",
                pct(p.weekly),
                pct(p.five_hour),
                date(p.week_reset, zone)
            ),
        ];
        if self.signed_in {
            lines.push(self.burn_line());
        }
        if self.provider == "openai" {
            let banked = self.banked_resets.as_ref().map_or_else(
                || "unknown".into(),
                |b| match b.earliest_expires_at {
                    Some(at) if at != 0.0 => {
                        format!("{} (earliest {})", b.available_count, date(Some(at), zone))
                    }
                    _ => b.available_count.to_string(),
                },
            );
            lines.push(format!("  banked resets: {banked}"));
        }
        let agents = if self.sessions.is_empty() {
            "(none)".into()
        } else {
            self.sessions
                .iter()
                .map(|s| quote(&s.name, 40))
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!("  agents on it: {agents}"));
        lines
    }

    fn advice(&self, zone: &TimeZone, now: f64, lines: &mut Vec<String>) {
        let Some(banked) = self
            .banked_resets
            .as_ref()
            .filter(|b| self.provider == "openai" && b.available_count > 0.0)
        else {
            return;
        };
        if let Some(at) = banked.earliest_expires_at {
            let left = at - now;
            if left > 0.0 && left <= 72.0 * HOUR_MS {
                lines.push(format!(
                    "  ! a banked reset expires in {} h ({})",
                    hours(left),
                    date(Some(at), zone)
                ));
            }
        }
        lines.push(self.advice_timing(now));
        lines.push("  Reverie never redeems one: apply it from the provider's own account page for this login".into());
    }

    fn advice_timing(&self, now: f64) -> String {
        let until = self.pace.week_reset.map(|at| at - now);
        match (self.signed_in, self.pace.weekly, until) {
            (false, _, _) => "  signed out: the last reading may be stale; sign in before judging whether to apply one".into(),
            (_, _, Some(left)) if left <= 0.0 => "  the recorded weekly reset has passed, so this reading is stale; check current use before applying one".into(),
            (_, None, _) => "  apply one only at 100% of the week; current use is unknown".into(),
            (_, Some(weekly), _) if weekly < 100.0 => format!("  not now: the week is at {}; apply one only at 100%", pct(Some(weekly))),
            (_, _, Some(left)) if left <= 24.0 * HOUR_MS => format!("  not now: the week resets in {} h anyway; keep the banked reset", hours(left)),
            _ => {
                let wait = until.map_or_else(String::new, |left| format!(" with {} h to its reset", hours(left)));
                format!("  the week is at 100%{wait}: a banked reset can be applied now")
            }
        }
    }
}

impl Request {
    fn select(&self, name: &str, zone: &TimeZone, now: f64) -> Report {
        let want = name.trim().to_lowercase();
        let indexed = self.accounts.iter().enumerate();
        if let Some((index, account)) = indexed
            .clone()
            .find(|(_, row)| row.id.to_lowercase() == want)
        {
            return selected(index, account, zone, now);
        }
        let mut hits = indexed.filter(|(_, row)| row.label.to_lowercase() == want);
        let Some((index, account)) = hits.next() else {
            return Report::Missing {
                text: format!("no account {} visible to this session", quote(name, 80)),
            };
        };
        let Some((_, other)) = hits.next() else {
            return selected(index, account, zone, now);
        };
        let ids = [account, other]
            .into_iter()
            .chain(hits.map(|(_, row)| row))
            .map(|row| quote(&row.id, 80))
            .collect::<Vec<_>>()
            .join(", ");
        Report::Ambiguous {
            text: format!(
                "more than one visible plan is named {}; use a plan ID: {ids}",
                quote(name, 80)
            ),
        }
    }

    fn report(self, now: f64) -> Report {
        let zone = load_zone(&self.time_zone).unwrap_or(TimeZone::UTC);
        if let Some(name) = self.name.as_deref() {
            return self.select(name, &zone, now);
        }
        let text = if self.accounts.is_empty() {
            "(no account visible to this session)".into()
        } else {
            self.accounts
                .iter()
                .flat_map(|a| a.lines(&zone))
                .collect::<Vec<_>>()
                .join("\n")
        };
        Report::List { text }
    }
}

fn selected(index: usize, account: &Account, zone: &TimeZone, now: f64) -> Report {
    let mut lines = account.lines(zone);
    account.advice(zone, now, &mut lines);
    Report::Selected {
        index,
        text: lines.join("\n"),
    }
}

/// Render only rows already scoped to this caller.
pub fn render_rows(
    accounts: impl Serialize,
    time_zone: String,
    name: Option<String>,
    now: f64,
) -> Option<Report> {
    let accounts = serde_json::from_value(serde_json::to_value(accounts).ok()?).ok()?;
    Some(
        Request {
            accounts,
            time_zone,
            name,
        }
        .report(now),
    )
}

/// Read the paired application's bounded report input.
pub fn render_wire(wire: &str) -> Option<Report> {
    if wire.len() > MAX_BYTES {
        return None;
    }
    let request: Request = serde_json::from_str(wire).ok()?;
    Some(request.report(Timestamp::now().as_millisecond() as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: f64 = 1_793_685_600_000.0;

    fn fixture() -> Account {
        serde_json::from_value(json!({
            "id": "acct-1",
            "label": "Codex Gmail",
            "provider": "openai",
            "signedIn": true,
            "pace": {
                "fiveHour": 10, "weekly": 100, "weekReset": NOW + 72.0 * HOUR_MS,
                "runsOutAt": NOW + 3600000.25, "burnBasis": "average"
            },
            "bankedResets": {"availableCount": 2, "earliestExpiresAt": NOW + 70.0 * HOUR_MS},
            "sessions": [{"name": "Work\u{001b}\nnext"}]
        }))
        .unwrap()
    }

    #[test]
    fn resolves_visible_labels_and_ids_and_keeps_report_text_safe() {
        for name in [" CODEX gmail ", "ACCT-1"] {
            let report = Request {
                accounts: vec![fixture()],
                time_zone: "America/New_York".into(),
                name: Some(name.into()),
            }
            .report(NOW);
            let Report::Selected { index: 0, text } = report else {
                panic!("expected one visible account");
            };
            assert!(text.contains("EST (at the weekly average)"), "{text}");
            assert!(text.contains("expires in 70 h"));
            assert!(text.contains("72 h to its reset"));
            assert!(text.contains("banked resets: 2"));
            assert!(!text.contains('\x1b'));
            assert!(!text.contains("\nnext"));
        }
        let empty = Request {
            accounts: vec![],
            time_zone: "UTC".into(),
            name: Some("missing".into()),
        }
        .report(NOW);
        assert!(
            matches!(empty, Report::Missing { text } if text == "no account \"missing\" visible to this session")
        );
    }

    #[test]
    fn refuses_ambiguous_labels_and_resolves_an_exact_id_first() {
        let mut other = fixture();
        other.id = "acct-2".into();
        let request = Request {
            accounts: vec![fixture(), other],
            time_zone: "UTC".into(),
            name: None,
        };
        let report = request.select("codex gmail", &TimeZone::UTC, NOW);
        assert!(
            matches!(report, Report::Ambiguous { text } if text.contains("acct-1") && text.contains("acct-2"))
        );
        assert!(matches!(
            request.select("acct-2", &TimeZone::UTC, NOW),
            Report::Selected { index: 1, .. }
        ));
    }

    #[test]
    fn banked_reset_advice_preserves_the_thresholds_and_stale_readings() {
        let mut account = fixture();
        assert!(account.advice_timing(NOW).contains("can be applied now"));
        account.pace.week_reset = Some(NOW + 24.0 * HOUR_MS);
        assert!(account.advice_timing(NOW).contains("resets in 24 h anyway"));
        account.pace.weekly = Some(64.0);
        assert!(account.advice_timing(NOW).contains("week is at 64%"));
        account.pace.weekly = None;
        assert!(
            account
                .advice_timing(NOW)
                .contains("current use is unknown")
        );
        account.pace.week_reset = Some(NOW - HOUR_MS);
        assert!(
            account
                .advice_timing(NOW)
                .contains("recorded weekly reset has passed")
        );
        account.signed_in = false;
        assert!(account.advice_timing(NOW).contains("signed out"));
        account.provider = "anthropic".into();
        let mut lines = Vec::new();
        account.advice(&TimeZone::UTC, NOW, &mut lines);
        assert!(lines.is_empty());
    }
}
