use super::{Error, draft, payload, write::VisibleMessage};
use reverie_contracts::js_json::{Object, Value};
use reverie_core::journal_source::{Observation, Verdict};
use serde_json::value::RawValue;

pub(super) type Observer<'a> = dyn FnMut(&str, &str) -> Result<Option<VisibleMessage>, Error> + 'a;

pub(super) struct Check<'a> {
    source: &'a Object,
    pub id: String,
    pub verdict: Verdict,
}

pub(super) fn check<'a>(
    source: &'a Value,
    read: &mut Option<&mut Observer<'_>>,
    turn_at: Option<f64>,
) -> Result<Check<'a>, Error> {
    let source = payload::object(source).ok_or(Error::InvalidStoredPayload)?;
    let (id, verdict) = assess(source, read, turn_at)?;
    Ok(Check {
        source,
        id,
        verdict,
    })
}

fn assess(
    source: &Object,
    read: &mut Option<&mut Observer<'_>>,
    turn_at: Option<f64>,
) -> Result<(String, Verdict), Error> {
    let Some(read) = read.as_mut() else {
        return Ok((String::new(), Verdict::Unchecked));
    };
    let Some(quote) = source.get("quote").and_then(draft::units) else {
        return Ok((String::new(), Verdict::Reference));
    };
    let id = field(source, "id")?;
    let room = field(source, "roomId")?;
    let message = read(&room, &id)?;
    let observation = match &message {
        Some(message) => Observation::Message {
            text: &message.text,
            quote,
            at: message.at,
            turn_at,
        },
        None => Observation::Unavailable,
    };
    Ok((id, observation.assess()))
}

fn field(source: &Object, name: &str) -> Result<String, Error> {
    source
        .get(name)
        .and_then(payload::text)
        .ok_or(Error::InvalidStoredPayload)
}

impl Check<'_> {
    pub(super) fn render(&self, shared: bool) -> Result<Box<RawValue>, Error> {
        let mut source = self.source.clone();
        let withhold = self.verdict.withhold(shared, source.get("quote").is_some());
        let detail = self.verdict.detail();
        let detail = if withhold {
            payload::set(&mut source, "quote", payload::string(""));
            format!("{detail}; the author's quote is withheld because you cannot confirm it")
        } else {
            detail.to_owned()
        };
        payload::set(
            &mut source,
            "status",
            payload::string(self.verdict.status()),
        );
        payload::set(&mut source, "detail", payload::string(&detail));
        if withhold {
            payload::set(&mut source, "quoteWithheld", Value::Bool(true));
        }
        payload::raw(&Value::Object(source))
    }
}
