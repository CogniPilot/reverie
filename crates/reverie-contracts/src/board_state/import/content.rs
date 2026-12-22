use super::{
    Context, Object, Result, Value, board_decisions, decision_problem,
    input::{clipped, id, object, optional_text, rows, string_field, text},
    js_json,
    time::Calendar,
};

pub(super) struct Content {
    pub(super) plans: Object,
    pub(super) agents: Object,
    pub(super) wins: Vec<Value>,
    pub(super) blockers: Vec<Value>,
    pub(super) decisions: Vec<Value>,
    pub(super) unmatched: Vec<Vec<u16>>,
}

impl Content {
    pub(super) fn parse(
        file: &Object,
        context: &Context,
        calendar: &Calendar<'_>,
        by: &str,
        now: u64,
    ) -> Result<Self> {
        let (agents, unmatched) = agents(file, context, by, now)?;
        Ok(Self {
            plans: plans(file)?,
            agents,
            wins: rows(file, "wins")?
                .iter()
                .map(|row| timed(row, calendar, "wins", "at", 'w'))
                .collect::<Result<_>>()?,
            blockers: rows(file, "blockers")?
                .iter()
                .map(|row| timed(row, calendar, "blockers", "since", 'b'))
                .collect::<Result<_>>()?,
            decisions: rows(file, "decisions")?
                .iter()
                .map(|row| decision(row, now))
                .collect::<Result<_>>()?,
            unmatched,
        })
    }
}

fn plans(file: &Object) -> Result<Object> {
    let mut imported = Object::default();
    if let Some(value) = file.get("plans").filter(|value| **value != Value::Null) {
        let plans = object(value, "plans")?;
        for (key, value) in plans.entries() {
            let plan = object(value, "plan")?;
            let mut next = Object::default();
            for field in ["name", "who"] {
                next.set(field, Value::String(optional_text(plan, field)?.to_vec()));
            }
            imported.insert(key.clone(), Value::Object(next));
        }
    }
    Ok(imported)
}

type Agents = (Object, Vec<Vec<u16>>);

fn agents(file: &Object, context: &Context, by: &str, now: u64) -> Result<Agents> {
    let mut matched = Object::default();
    let mut unmatched = Vec::new();
    for row in rows(file, "agents")? {
        let agent = object(row, "agent")?;
        let who = string_field(agent, "who")?;
        let Some(id) = context.employee(who) else {
            unmatched.push(who.to_vec());
            continue;
        };
        if super::super::validation::proto_key(id) {
            continue;
        }
        let mut next = Object::default();
        next.set("focus", clipped(optional_text(agent, "focus")?, 500));
        next.set(
            "receipts",
            Value::Array(rows(agent, "receipts")?.iter().take(20).cloned().collect()),
        );
        next.set("updatedAt", Value::Number(now as f64));
        next.set("updatedBy", text(by));
        matched.insert(id.to_vec(), Value::Object(next));
    }
    Ok((matched, unmatched))
}

fn timed(
    row: &Value,
    calendar: &Calendar<'_>,
    kind: &str,
    field: &str,
    prefix: char,
) -> Result<Value> {
    let row = object(row, kind)?;
    let at = calendar.stamp(string_field(row, field)?)?;
    let who = string_field(row, "who")?;
    let body = string_field(row, "text")?;
    let mut next = Object::default();
    next.set(
        "id",
        id(
            prefix,
            &[
                &at.to_string(),
                &String::from_utf16_lossy(who),
                &String::from_utf16_lossy(body),
            ],
        ),
    );
    next.set(field, Value::Number(at as f64));
    next.set("who", Value::String(who.to_vec()));
    next.set("text", Value::String(body.to_vec()));
    if prefix == 'b' {
        next.set("owner", Value::String(string_field(row, "owner")?.to_vec()));
        let severity = row
            .get("sev")
            .and_then(|value| match value {
                Value::String(value) if value.iter().copied().eq("low".encode_utf16()) => {
                    Some("low")
                }
                Value::String(value) if value.iter().copied().eq("high".encode_utf16()) => {
                    Some("high")
                }
                _ => None,
            })
            .unwrap_or("med");
        next.set("sev", text(severity));
    }
    Ok(Value::Object(next))
}

fn decision(row: &Value, now: u64) -> Result<Value> {
    let row = object(row, "decision")?;
    let mut next = Object::default();
    for field in ["id", "text"] {
        next.set(field, Value::String(string_field(row, field)?.to_vec()));
    }
    next.set(
        "where",
        Value::String(optional_text(row, "where")?.to_vec()),
    );
    if let Some(options) = row.get("options").filter(|value| js_json::truthy(value)) {
        next.set(
            "options",
            board_decisions::schema::options(options).map_err(decision_problem)?,
        );
    }
    next.set("at", Value::Number(now as f64));
    Ok(Value::Object(next))
}
