use super::{INVALID, MAX_BYTES};
use crate::error::{Result, StoreFault, need};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::assignment_goal::{Record, Shown, State, Update, prompt::InitialGoal};

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

pub(super) fn parse(wire: &str) -> Result<Value> {
    need(wire.len() <= MAX_BYTES, StoreFault::StoreBound)?;
    let value = js_json::parse(wire, 8).map_err(|_| INVALID)?;
    check(&value)?;
    Ok(value)
}

pub(super) fn check(value: &Value) -> Result<()> {
    if valid(value, true) {
        Ok(())
    } else {
        Err(INVALID)
    }
}

fn valid(value: &Value, full: bool) -> bool {
    let Value::Object(record) = value else {
        return false;
    };
    let text = string_len(record.get("text"), 1, 4_000);
    let items = matches!(record.get("items"), Some(Value::Array(items))
        if items.len() <= 100 && items.iter().all(|id| string_len(Some(id), 1, 64)));
    let at = time(record.get("at"));
    let key = record.get("key");
    let input_at = record.get("inputAt");
    if !(text && items && at.is_some() && (key.is_none() || string_len(key, 0, 16_384)))
        || input_at.is_some()
            && !time(input_at)
                .zip(at)
                .is_some_and(|(input, at)| input <= at)
    {
        return false;
    }
    let required = 3 + usize::from(key.is_some()) + usize::from(input_at.is_some());
    if !full {
        return record.len() == required;
    }
    let previous = record.get("previous");
    let exact_keys = record.len() == required + 1 + usize::from(previous.is_some());
    exact_keys && state(record).is_some() && previous.is_none_or(|shown| valid(shown, false))
}

fn time(value: Option<&Value>) -> Option<f64> {
    let Value::Number(at) = value? else {
        return None;
    };
    ((0.0..=MAX_SAFE_INTEGER).contains(at) && at.fract() == 0.0).then_some(*at)
}

fn state(record: &Object) -> Option<State> {
    State::from_code(&String::from_utf16(units(record.get("state")?)?).ok()?)
}

fn units(value: &Value) -> Option<&[u16]> {
    match value {
        Value::String(text) => Some(text),
        _ => None,
    }
}

struct GoalView<'a> {
    text: &'a [u16],
    items: Vec<&'a [u16]>,
    at: f64,
    input_at: f64,
    key: Option<&'a [u16]>,
}

impl<'a> GoalView<'a> {
    fn get(object: &'a Object) -> Option<Self> {
        let Value::Array(items) = object.get("items")? else {
            return None;
        };
        let Value::Number(at) = object.get("at")? else {
            return None;
        };
        Some(Self {
            text: units(object.get("text")?)?,
            items: items.iter().map(units).collect::<Option<_>>()?,
            at: *at,
            input_at: time(object.get("inputAt")).unwrap_or(*at),
            key: object.get("key").and_then(units),
        })
    }

    fn shown(&self) -> Shown<'_> {
        Shown {
            text: self.text,
            items: &self.items,
            at: self.at,
            key: self.key,
        }
    }

    fn start_command(&self) -> Option<(u64, String)> {
        let line = format!("/goal {}", String::from_utf16_lossy(self.text));
        InitialGoal::parse(&line)?;
        Some((self.input_at as u64, line))
    }
}

pub(super) struct View<'a> {
    goal: GoalView<'a>,
    pub(super) state: State,
    previous: Option<GoalView<'a>>,
}

impl<'a> View<'a> {
    pub(super) fn get(value: &'a Value) -> Option<Self> {
        let Value::Object(object) = value else {
            return None;
        };
        let previous = match object.get("previous") {
            Some(Value::Object(previous)) => Some(GoalView::get(previous)?),
            Some(_) => return None,
            None => None,
        };
        Some(Self {
            goal: GoalView::get(object)?,
            state: state(object)?,
            previous,
        })
    }

    pub(super) fn record(&self) -> Record<'_> {
        Record {
            goal: self.goal.shown(),
            state: self.state,
            previous: self.previous.as_ref().map(GoalView::shown),
        }
    }

    pub(super) fn start_command(&self) -> Option<(u64, String)> {
        self.goal.start_command()
    }

    pub(super) fn previous_command(&self) -> Option<(u64, String)> {
        self.previous.as_ref()?.start_command()
    }

    pub(super) fn input_at(&self) -> f64 {
        self.goal.input_at
    }
}

pub(super) fn proposed(goal: Shown<'_>, previous: Option<(Shown<'_>, f64)>) -> Value {
    let mut record = shown(goal, goal.at);
    record.set(
        "state",
        Value::String(State::Typed.code().encode_utf16().collect()),
    );
    if let Some((previous, input_at)) = previous {
        record.set("previous", Value::Object(shown(previous, input_at)));
    }
    Value::Object(record)
}

pub(super) fn updated(update: Update<'_>, input_at: f64) -> Value {
    let mut record = shown(update.goal, input_at);
    record.set(
        "state",
        Value::String(update.state.code().encode_utf16().collect()),
    );
    Value::Object(record)
}

pub(super) fn retime(value: &Value, input_at: u64, at: u64) -> Result<Value> {
    let Value::Object(mut record) = value.clone() else {
        return Err(INVALID);
    };
    record.set("at", Value::Number(at as f64));
    if input_at != at {
        record.set("inputAt", Value::Number(input_at as f64));
    }
    let value = Value::Object(record);
    check(&value)?;
    Ok(value)
}

fn shown(goal: Shown<'_>, input_at: f64) -> Object {
    let mut record = Object::default();
    record.set("text", Value::String(goal.text.to_vec()));
    record.set(
        "items",
        Value::Array(
            goal.items
                .iter()
                .map(|id| Value::String(id.to_vec()))
                .collect(),
        ),
    );
    record.set("at", Value::Number(goal.at));
    if input_at != goal.at {
        record.set("inputAt", Value::Number(input_at));
    }
    if let Some(key) = goal.key {
        record.set("key", Value::String(key.to_vec()));
    }
    record
}

fn string_len(value: Option<&Value>, min: usize, max: usize) -> bool {
    matches!(value, Some(Value::String(text)) if (min..=max).contains(&text.len()))
}
