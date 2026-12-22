//! Merges quota readings under the guarded file lock. A failed publication
//! returns the observed view and replayable samples without replacing a
//! damaged history or claiming that a lost write was rolled back.
use crate::private_document::{Document, Edit, Snapshot};
use crate::{StoreError, StoreFault, private_fs::owned_stamp};
use reverie_contracts::plan_usage_history_v1::{
    FILE, History, MARKS_FILE, MAX_FILE_BYTES, Observation, Report, Sample,
};
use reverie_core::plan_sampling::{
    SampleAction, action, fresh_statusline, stale_before, within_retention,
};
use serde::Deserialize;
use serde_json::Number;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    time::Duration,
};

const DOCUMENT: Document<'static> = Document {
    name: FILE,
    lock: "plan-usage-history.lock",
    temporary: ".plan-usage-history-",
    bound: MAX_FILE_BYTES,
    stamp: owned_stamp,
};
const MARKS: Document<'static> = Document {
    name: MARKS_FILE,
    lock: "plan-usage-marks.lock",
    temporary: ".plan-usage-marks-",
    bound: 4 << 20,
    stamp: owned_stamp,
};

#[derive(Deserialize)]
struct Mark {
    account: String,
    at: Number,
}

type Marks = BTreeMap<String, HashSet<u64>>;

pub struct Samples<'a> {
    pub root: &'a Path,
    pub at: Number,
    pub observations: Vec<Observation>,
    pub pending: History,
}

pub fn refresh(request: Samples<'_>) -> Report {
    let root = request.root;
    let marks = read_marks(root);
    let now = time(&request.at);
    let mut pending = request.pending;
    let had_pending = !pending.is_empty();
    pending.retain(|_, samples| {
        samples.retain(|sample| within_retention(time(&sample.at), now));
        !samples.is_empty()
    });
    for observation in request.observations {
        if let Some((account, sample)) = admit(observation, &request.at) {
            append(pending.entry(account).or_default(), sample);
        }
    }
    let mut result = publish(root, &marks, pending, had_pending);
    result.stale_before = stale_before(now);
    result
}

fn admit(observation: Observation, at: &Number) -> Option<(String, Sample)> {
    let (account, weekly, reset_at) = match observation {
        Observation::Provider {
            account,
            weekly,
            reset_at,
        } => (account, weekly, reset_at),
        Observation::Statusline {
            account,
            weekly,
            reset_at,
            as_of,
        } if fresh_statusline(time(at), time(&as_of)) => (account, weekly, reset_at),
        Observation::Statusline { .. } => return None,
    };
    Some((
        account,
        Sample {
            at: at.clone(),
            weekly,
            reset_at,
            misattributed: None,
            extensions: BTreeMap::new(),
        },
    ))
}

fn publish(root: &Path, marks: &Marks, pending: History, had_pending: bool) -> Report {
    if pending.is_empty() && marks.is_empty() {
        return match read(root) {
            Ok(history) => report(history, pending, false, None),
            Err(error) => report(None, pending, false, Some(error.code())),
        };
    }
    let mut view = None;
    let receipt = DOCUMENT.update(root, Duration::from_secs(2), |snapshot| {
        let Some(mut history) = decode(snapshot) else {
            return Ok(Edit::Keep(false));
        };
        let changed = apply(&mut history, &pending, marks);
        let bytes = changed.then(|| serde_json::to_vec(&history));
        view = Some(history);
        match bytes {
            Some(bytes) => Ok(Edit::Replace(
                bytes.map_err(|_| StoreError::Refused(StoreFault::StoreBound))?,
                true,
            )),
            None if had_pending => Ok(Edit::Confirm(true)),
            None => Ok(Edit::Keep(false)),
        }
    });
    match receipt {
        Ok(saved) if view.is_some() => report(view, History::new(), saved, None),
        Ok(_) => report(None, pending, false, Some("HISTORY_INVALID")),
        Err(error) => {
            let observed = view.or_else(|| {
                let mut history = read(root).ok().flatten()?;
                apply(&mut history, &pending, marks);
                Some(history)
            });
            report(observed, pending, false, Some(error.code()))
        }
    }
}

fn report(
    history: Option<History>,
    pending: History,
    saved: bool,
    error_code: Option<&'static str>,
) -> Report {
    Report {
        error_code: error_code.or_else(|| history.is_none().then_some("HISTORY_INVALID")),
        history,
        pending,
        saved,
        stale_before: 0.0,
    }
}

fn read(root: &Path) -> Result<Option<History>, StoreError> {
    DOCUMENT.read(root).map(|snapshot| decode(&snapshot))
}

fn decode(snapshot: &Snapshot) -> Option<History> {
    match snapshot.existing() {
        Some(bytes) => serde_json::from_slice(bytes).ok(),
        None => Some(History::new()),
    }
}

fn read_marks(root: &Path) -> Marks {
    let mut marks = Marks::new();
    let Ok(snapshot) = MARKS.read(root) else {
        return marks;
    };
    let Some(values) = snapshot
        .existing()
        .and_then(|bytes| serde_json::from_slice::<Vec<serde_json::Value>>(bytes).ok())
    else {
        return marks;
    };
    for value in values {
        if let Ok(mark) = serde_json::from_value::<Mark>(value) {
            marks
                .entry(mark.account)
                .or_default()
                .insert(time_key(&mark.at));
        }
    }
    marks
}

fn apply(history: &mut History, pending: &History, marks: &Marks) -> bool {
    let mut changed = false;
    for (account, samples) in pending {
        let old = history.entry(account.clone()).or_default();
        for sample in samples {
            changed |= append(old, sample.clone());
        }
    }
    for (account, times) in marks {
        let Some(samples) = history.get_mut(account) else {
            continue;
        };
        for sample in samples.iter_mut().filter(|sample| {
            sample.misattributed != Some(true) && times.contains(&time_key(&sample.at))
        }) {
            sample.misattributed = Some(true);
            changed = true;
        }
    }
    changed
}

fn append(samples: &mut Vec<Sample>, mut sample: Sample) -> bool {
    let observed = time(&sample.at);
    let previous_count = samples.len();
    samples.retain(|old| within_retention(time(&old.at), observed));
    let pruned = previous_count != samples.len();
    match action(samples.last().map(|old| time(&old.at)), observed) {
        SampleAction::Ignore => pruned,
        SampleAction::Replace => {
            let previous = samples
                .last_mut()
                .expect("replacement requires existing point");
            if time(&previous.at) == observed {
                sample.misattributed = previous.misattributed;
                sample.extensions.clone_from(&previous.extensions);
            }
            let changed = *previous != sample || pruned;
            *previous = sample;
            changed
        }
        SampleAction::Append => {
            samples.push(sample);
            true
        }
    }
}

fn time(value: &Number) -> f64 {
    value.as_f64().expect("JSON number is finite")
}

fn time_key(value: &Number) -> u64 {
    (time(value) + 0.0).to_bits()
}
