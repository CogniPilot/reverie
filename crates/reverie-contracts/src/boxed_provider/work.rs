use super::{BOUND, InvalidObservation, Value, digits, integer, object, string};

pub struct OtherWork {
    pub processes: f64,
    pub names: Vec<String>,
    pub agent: bool,
    pub cpu_used_ms: Option<f64>,
}

impl OtherWork {
    pub fn decode(text: &str) -> Result<Self, InvalidObservation> {
        decode(text).ok_or(InvalidObservation)
    }
}

fn decode(text: &str) -> Option<OtherWork> {
    let data = object(text, BOUND, 2)?;
    if data.len() != 6
        || data.get("version") != Some(&Value::Number(1.0))
        || string(&data, "purpose")?.as_str() != "reverie-laptop-other-work-v1"
    {
        return None;
    }
    let Value::Bool(agent) = data.get("agent")? else {
        return None;
    };
    let Value::Array(names) = data.get("names")? else {
        return None;
    };
    if names.len() > 5 {
        return None;
    }
    Some(OtherWork {
        processes: integer(data.get("others")?, 0, 4_194_304)?,
        names: names.iter().map(name).collect::<Option<_>>()?,
        agent: *agent,
        cpu_used_ms: cpu_used_ms(data.get("cpuUsec")?)?,
    })
}

fn name(value: &Value) -> Option<String> {
    let Value::String(units) = value else {
        return None;
    };
    let text = String::from_utf16(units).ok()?;
    ((1..=16).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._+?-".contains(&byte)))
    .then_some(text)
}

fn cpu_used_ms(data: &Value) -> Option<Option<f64>> {
    if *data == Value::Null {
        return Some(None);
    }
    let Value::String(units) = data else {
        return None;
    };
    let text = String::from_utf16(units).ok()?;
    if !(1..=20).contains(&text.len()) || !digits(&text) {
        return None;
    }
    let used = (text.parse::<f64>().ok()? / 1000.0).floor();
    Some((used <= 9_007_199_254_740_991.0).then_some(used))
}
