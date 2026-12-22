use super::{COST_HISTORY_MS, CostSample};
use std::collections::BTreeMap;

pub const SAMPLE_MS: u64 = 60_000;

pub type History = BTreeMap<String, Vec<CostSample>>;

pub fn record(history: &mut History, session: &str, sample: CostSample) -> bool {
    if history
        .get(session)
        .and_then(|readings| readings.last())
        .is_some_and(|last| last.at > sample.at)
    {
        return false;
    }
    let cutoff = sample.at - COST_HISTORY_MS;
    history.retain(|_, readings| readings.last().is_some_and(|last| last.at > cutoff));
    let readings = history.entry(session.to_owned()).or_default();
    readings.retain(|reading| reading.at > cutoff);
    append(readings, sample);
    true
}

pub fn merge(history: &mut History, pending: &History) {
    for (session, samples) in pending {
        let readings = history.entry(session.clone()).or_default();
        let mut combined = std::mem::take(readings);
        combined.extend_from_slice(samples);
        combined.sort_by(|left, right| left.at.total_cmp(&right.at));
        for sample in combined {
            append(readings, sample);
        }
    }
    if let Some(at) = pending
        .values()
        .flatten()
        .map(|sample| sample.at)
        .reduce(f64::max)
    {
        history.retain(|_, readings| {
            readings.retain(|reading| reading.at > at - COST_HISTORY_MS);
            !readings.is_empty()
        });
    }
}

fn append(readings: &mut Vec<CostSample>, sample: CostSample) {
    match readings.last_mut() {
        Some(last) if minute(last.at) == minute(sample.at) => *last = sample,
        _ => readings.push(sample),
    }
}

fn minute(at: f64) -> u64 {
    at as u64 / SAMPLE_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_sample_wins_and_other_sessions_age_out() {
        let mut history = History::new();
        let fresh = |at, cost| CostSample { at, cost };
        record(&mut history, "old", fresh(1.0, 1.0));
        record(&mut history, "current", fresh(100.0, 1.0));
        record(&mut history, "current", fresh(200.0, 2.0));
        record(&mut history, "current", fresh(150.0, 10.0));
        record(&mut history, "current", fresh(60_200.0, 3.0));
        assert_eq!(
            history["current"],
            [fresh(200.0, 2.0), fresh(60_200.0, 3.0)]
        );
        record(&mut history, "current", fresh(COST_HISTORY_MS + 1.0, 4.0));
        assert!(!history.contains_key("old"));
        assert_eq!(history["current"].len(), 3);
    }

    #[test]
    fn replay_replaces_the_same_sample_without_erasing_a_newer_report() {
        let mut history = History::from([(
            "a".into(),
            vec![CostSample {
                at: 120_000.0,
                cost: 3.0,
            }],
        )]);
        let earlier = CostSample {
            at: 10_000.0,
            cost: 1.0,
        };
        let pending = History::from([("a".into(), vec![earlier])]);
        merge(&mut history, &pending);
        merge(&mut history, &pending);
        assert_eq!(history["a"].len(), 2);
        assert_eq!(history["a"][0], earlier);
        assert_eq!(history["a"][1].cost, 3.0);
    }

    #[test]
    fn frequent_reports_do_not_keep_replacing_the_start_of_the_cost_window() {
        let mut history = History::new();
        for at in (0..180_000).step_by(10_000) {
            record(
                &mut history,
                "a",
                CostSample {
                    at: f64::from(at),
                    cost: 1.0,
                },
            );
        }
        let times: Vec<_> = history["a"].iter().map(|sample| sample.at as u64).collect();
        assert_eq!(times, [50_000, 110_000, 170_000]);
    }
}
