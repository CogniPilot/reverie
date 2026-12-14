use super::{MAX_APPLIED, MAX_CI, MAX_GATES, MAX_HEADS, MAX_REVIEWS, TIME, units};
use crate::{
    board_issues::BoardError,
    js_json::{self, Object, Value},
};

type Result<T> = std::result::Result<T, BoardError>;

pub(super) struct Record(Object);

impl Record {
    pub(super) fn parse(raw: &str) -> Result<Self> {
        let prior = if raw == "null" {
            None
        } else {
            Some(Value::Object(parse_object(raw)?))
        };
        Self::from_value(prior)
    }

    pub(super) fn from_value(prior: Option<Value>) -> Result<Self> {
        match prior {
            Some(Value::Object(track)) => Ok(Self(track)),
            Some(_) => Err(BoardError::unavailable()),
            None => Ok(Self::empty()),
        }
    }

    fn empty() -> Self {
        let mut track = Object::default();
        for field in ["heads", "reviews", "applied"] {
            track.set(field, Value::Array(Vec::new()));
        }
        Self(track)
    }

    pub(super) fn into_json(self) -> String {
        encode(self.into_value())
    }

    pub(super) fn into_value(self) -> Value {
        Value::Object(self.0)
    }

    pub(super) fn identify(&mut self, input: &Object) -> Result<()> {
        let identity = selected(input, &["repository", "number"]);
        if let Some(existing) = self.0.get("pr") {
            let existing = object(existing)?;
            if existing.get("repository") != identity.get("repository")
                || existing.get("number") != identity.get("number")
            {
                let repository = display(required(existing, "repository")?);
                let number = encode(required(existing, "number")?.clone());
                return Err(BoardError::new(
                    409,
                    format!("This card already tracks {repository}#{number}"),
                ));
            }
        }
        self.0.set("pr", Value::Object(identity));
        Ok(())
    }

    pub(super) fn add_head(&mut self, input: &Object, stamp: &Stamp) -> Result<()> {
        let sha = required(input, "sha")?;
        let gates = open_gates(self.latest()?, sha, stamp)?;
        if list(&self.0, "heads")?.len() >= MAX_HEADS {
            return Err(BoardError::new(
                409,
                "This track has the most heads it can hold",
            ));
        }
        for review in list_mut(&mut self.0, "reviews")? {
            let review = object_mut(review)?;
            if !marked(review.get("supersededAt")) {
                review.set("supersededAt", stamp.at.clone());
            }
        }
        let mut head = selected(input, &["sha", "base", "seal"]);
        stamp.write(&mut head);
        head.set("gates", Value::Array(gates));
        head.set("ci", Value::Array(Vec::new()));
        list_mut(&mut self.0, "heads")?.push(Value::Object(head));
        if let Some(branch) = input.get("branch") {
            self.0.set("branch", branch.clone());
        }
        Ok(())
    }

    pub(super) fn add_review(&mut self, input: &Object, stamp: &Stamp) -> Result<()> {
        let actual = self.latest_sha("reviewing it")?;
        let intended = required(input, "head")?;
        if !same_commit(actual, intended) {
            return Err(BoardError::new(
                409,
                format!(
                    "The latest head is {}, not {}; review the latest head",
                    display(actual),
                    display(intended)
                ),
            ));
        }
        check_review(input)?;
        let mut review = Object::default();
        review.set("head", actual.clone());
        extend(
            &mut review,
            input,
            &["kind", "verdict", "bodySha256", "source"],
        );
        stamp.write(&mut review);
        add_observation(
            &mut self.0,
            "reviews",
            review,
            MAX_REVIEWS,
            "This track has the most reviews it can hold",
        )
    }

    pub(super) fn add_applied(&mut self, input: &Object, stamp: &Stamp) -> Result<()> {
        let head = self.require_latest(input, "applying a body")?;
        let digest = required(input, "bodySha256")?;
        let approved = approved_body(list(&self.0, "reviews")?, head) == Some(digest);
        let mut applied = Object::default();
        applied.set("head", head.clone());
        applied.set("bodySha256", digest.clone());
        applied.set("approved", Value::Bool(approved));
        stamp.write(&mut applied);
        add_observation(
            &mut self.0,
            "applied",
            applied,
            MAX_APPLIED,
            "This track has the most bodies it can hold",
        )
    }

    pub(super) fn set_gate(&mut self, input: &Object, stamp: &Stamp) -> Result<()> {
        self.require_latest(input, "checking a gate")?;
        let head = self.latest_mut()?;
        let mut gate = selected(input, &["name", "state", "note"]);
        stamp.write(&mut gate);
        let gates = list_mut(head, "gates")?;
        let name = input.get("name");
        if let Some(prior) = gates
            .iter_mut()
            .find(|entry| object(entry).is_ok_and(|entry| entry.get("name") == name))
        {
            *prior = Value::Object(gate);
        } else {
            append(
                gates,
                gate,
                MAX_GATES,
                "This head has the most gates it can hold",
            )?;
        }
        Ok(())
    }

    pub(super) fn add_ci(&mut self, input: &Object, stamp: &Stamp) -> Result<()> {
        self.require_latest(input, "recording a CI result")?;
        let head = self.latest_mut()?;
        if head.get("ci").is_none() {
            head.set("ci", Value::Array(Vec::new()));
        }
        let mut observation = selected(input, &["name", "conclusion", "url"]);
        stamp.write(&mut observation);
        add_observation(
            head,
            "ci",
            observation,
            MAX_CI,
            "This head has the most CI results it can hold",
        )
    }

    fn latest(&self) -> Result<Option<&Object>> {
        list(&self.0, "heads")?.last().map(object).transpose()
    }

    fn latest_mut(&mut self) -> Result<&mut Object> {
        let head = list_mut(&mut self.0, "heads")?
            .last_mut()
            .ok_or_else(BoardError::unavailable)?;
        object_mut(head)
    }

    fn latest_sha(&self, what: &str) -> Result<&Value> {
        let latest = self
            .latest()?
            .ok_or_else(|| BoardError::new(409, format!("Record the head before {what}")))?;
        required(latest, "sha")
    }

    fn require_latest(&self, input: &Object, what: &str) -> Result<&Value> {
        let actual = self.latest_sha(what)?;
        let intended = required(input, "head")?;
        if !same_commit(actual, intended) {
            return Err(BoardError::new(
                409,
                format!(
                    "The latest head is {}, not {}; {what} is for an older head",
                    display(actual),
                    display(intended),
                ),
            ));
        }
        Ok(actual)
    }
}

fn open_gates(head: Option<&Object>, sha: &Value, stamp: &Stamp) -> Result<Vec<Value>> {
    let Some(head) = head else {
        return Ok(Vec::new());
    };
    if same_commit(required(head, "sha")?, sha) {
        return Err(BoardError::new(
            409,
            format!("{} is already the latest head", display(sha)),
        ));
    }
    list(head, "gates")?
        .iter()
        .map(|old| {
            let mut gate = Object::default();
            gate.set("name", required(object(old)?, "name")?.clone());
            gate.set("state", text("open"));
            stamp.write(&mut gate);
            Ok(Value::Object(gate))
        })
        .collect()
}

fn check_review(input: &Object) -> Result<()> {
    let text = input.get("kind").is_some_and(|value| named(value, "text"));
    match (text, input.get("bodySha256").is_some()) {
        (true, false) => Err(BoardError::new(
            400,
            "A text review names the body sha256 it read",
        )),
        (false, true) => Err(BoardError::new(
            400,
            "A source review carries no body digest",
        )),
        _ => Ok(()),
    }
}

pub(super) fn approved_body<'a>(reviews: &'a [Value], head: &Value) -> Option<&'a Value> {
    let latest = latest_review(reviews, head, "text")?;
    latest.get("verdict").filter(|value| named(value, "GO"))?;
    latest.get("bodySha256")
}

pub(super) fn latest_review<'a>(
    reviews: &'a [Value],
    head: &Value,
    kind: &str,
) -> Option<&'a Object> {
    reviews
        .iter()
        .rev()
        .filter_map(|value| object(value).ok())
        .find(|review| {
            !marked(review.get("supersededAt"))
                && review.get("kind").is_some_and(|value| named(value, kind))
                && review
                    .get("head")
                    .is_some_and(|value| same_commit(head, value))
        })
}

pub(super) fn same_commit(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::String(a), Value::String(b)) if a.starts_with(b) || b.starts_with(a))
}

pub(super) fn marked(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Number(at)) if *at != 0.0)
}

fn named(value: &Value, expected: &str) -> bool {
    matches!(value, Value::String(value) if value.iter().copied().eq(expected.encode_utf16()))
}

pub(super) fn display(value: &Value) -> String {
    units(value)
        .map(String::from_utf16_lossy)
        .unwrap_or_default()
}

fn selected(input: &Object, names: &[&str]) -> Object {
    let mut selected = Object::default();
    extend(&mut selected, input, names);
    selected
}

fn extend(output: &mut Object, input: &Object, names: &[&str]) {
    for name in names {
        if let Some(value) = input.get(name) {
            output.set(name, value.clone());
        }
    }
}

pub(super) fn required<'a>(input: &'a Object, field: &str) -> Result<&'a Value> {
    input.get(field).ok_or_else(BoardError::unavailable)
}

pub(super) fn list<'a>(object: &'a Object, field: &str) -> Result<&'a [Value]> {
    let Some(Value::Array(items)) = object.get(field) else {
        return Err(BoardError::unavailable());
    };
    Ok(items)
}

fn list_mut<'a>(object: &'a mut Object, field: &str) -> Result<&'a mut Vec<Value>> {
    let Some(Value::Array(items)) = object.get_mut(field) else {
        return Err(BoardError::unavailable());
    };
    Ok(items)
}

pub(super) fn object(value: &Value) -> Result<&Object> {
    let Value::Object(record) = value else {
        return Err(BoardError::unavailable());
    };
    Ok(record)
}

fn object_mut(value: &mut Value) -> Result<&mut Object> {
    let Value::Object(record) = value else {
        return Err(BoardError::unavailable());
    };
    Ok(record)
}

fn add_observation(
    output: &mut Object,
    field: &str,
    record: Object,
    limit: usize,
    full: &str,
) -> Result<()> {
    append(list_mut(output, field)?, record, limit, full)
}

fn append(items: &mut Vec<Value>, item: Object, limit: usize, full: &str) -> Result<()> {
    if items.len() >= limit {
        return Err(BoardError::new(409, full));
    }
    items.push(Value::Object(item));
    Ok(())
}

pub(super) struct Stamp {
    at: Value,
    by: Value,
}

impl Stamp {
    pub(super) fn observed(by: &[u16], at: u64) -> Result<Self> {
        let at = TIME
            .check(&Value::Number(at as f64))
            .map_err(|_| BoardError::unavailable())?;
        Ok(Self {
            at,
            by: Value::String(by.to_vec()),
        })
    }

    pub(super) fn parse(observations: &str) -> Result<Self> {
        let observations = parse_object(observations)?;
        let at = TIME
            .check(required(&observations, "at")?)
            .map_err(|_| BoardError::unavailable())?;
        let Some(by @ Value::String(_)) = observations.get("by") else {
            return Err(BoardError::unavailable());
        };
        Ok(Self { at, by: by.clone() })
    }

    fn write(&self, record: &mut Object) {
        record.set("at", self.at.clone());
        record.set("by", self.by.clone());
    }
}

pub(super) fn parse_object(raw: &str) -> Result<Object> {
    let Value::Object(object) = js_json::parse(raw, 16).map_err(|_| BoardError::unavailable())?
    else {
        return Err(BoardError::unavailable());
    };
    Ok(object)
}

pub(super) fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

pub(super) fn encode(value: Value) -> String {
    let mut output = String::new();
    js_json::stringify(&value, &mut output);
    output
}
