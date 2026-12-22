//! `reverie agent context`: the bounded current context of this employee, and a receipt that
//! names only a snapshot the office issued.
use crate::{
    api::{Method, Request},
    json::{Lookup, Object, Value, compact, display, object, safe_count, string},
    ui::{Deps, exit},
};

const UNAVAILABLE: &str = "Current self context or managed-input receipt unavailable; no startup consumption is inferred.";
const HARNESS: &str = "harness-reported-input";
const RETENTION: &str = "website-process-lifetime";
const STAGES: [&str; 2] = ["startup", "model-request"];
const TEXT_LIMIT: usize = 65536;

fn refused(deps: &mut Deps<'_>) -> u8 {
    deps.fail_plain(UNAVAILABLE, exit::REFUSED)
}

/// A string of at most `max` bytes of UTF-8.
fn text(value: Option<&Value>, max: usize) -> Option<&[u16]> {
    value
        .units()
        .filter(|units| String::from_utf16_lossy(units).len() <= max)
}

/// `^sha256:[0-9a-f]{64}$`
fn sha_text(text: &str) -> bool {
    text.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn sha(value: Option<&Value>) -> bool {
    value.text().is_some_and(|text| sha_text(&text))
}

/// `undefined`, or a digest.
fn optional_sha(value: Option<&Value>) -> bool {
    value.is_none() || sha(value)
}

fn as_object(value: Option<&Value>) -> Option<&Object> {
    match value {
        Some(Value::Object(object)) => Some(object),
        _ => None,
    }
}

/// An object with no property outside `allowed`.
fn only<'a>(value: Option<&'a Value>, allowed: &[&str]) -> Option<&'a Object> {
    as_object(value).filter(|object| {
        object.entries().iter().all(|(key, _)| {
            allowed
                .iter()
                .any(|name| key.iter().copied().eq(name.encode_utf16()))
        })
    })
}

/// `words.includes(String(value))`
fn one_of(value: Option<&Value>, words: &[&str]) -> bool {
    words.contains(&display(value).as_str())
}

fn section(value: &Value) -> Option<usize> {
    let section = Some(value);
    only(section, &["id", "label", "status", "text", "source"])?;
    let body = text(section.field("text"), TEXT_LIMIT)?;
    let source = section.field("source");
    (text(section.field("id"), 100).is_some()
        && text(section.field("label"), 300).is_some()
        && one_of(
            section.field("status"),
            &["configured", "missing", "captured"],
        )
        && (source.is_none() || text(source, 2000).is_some()))
    .then(|| String::from_utf16_lossy(body).len())
}

/// At most eight sections whose text together fits the limit.
fn sections(value: Option<&Value>) -> bool {
    let Some(items) = value.items().filter(|items| items.len() <= 8) else {
        return false;
    };
    let sizes: Option<Vec<usize>> = items.iter().map(section).collect();
    sizes.is_some_and(|sizes| sizes.iter().sum::<usize>() <= TEXT_LIMIT)
}

const REPORT_KEYS: [&str; 12] = [
    "employeeId",
    "sessionId",
    "sessionGeneration",
    "runtimeBinding",
    "generatedAt",
    "digest",
    "context",
    "sections",
    "stage",
    "reportedAt",
    "assurance",
    "retention",
];

/// A managed-input report of this employee.
fn report(value: Option<&Value>, employee: Option<&Value>) -> bool {
    let times = safe_count(value.field("generatedAt")).zip(safe_count(value.field("reportedAt")));
    only(value, &REPORT_KEYS).is_some()
        && optional_sha(value.field("runtimeBinding"))
        && value.field("employeeId") == employee
        && text(value.field("sessionId"), 100).is_some()
        && safe_count(value.field("sessionGeneration")).is_some_and(|generation| generation > 0.0)
        && times.is_some_and(|(generated, reported)| reported >= generated)
        && sha(value.field("digest"))
        && text(value.field("context"), TEXT_LIMIT).is_some()
        && sections(value.field("sections"))
        && one_of(value.field("stage"), &STAGES)
        && value.field("assurance").is_text(HARNESS)
        && value.field("retention").is_text(RETENTION)
}

const VIEW_KEYS: [&str; 11] = [
    "employeeId",
    "sessionId",
    "sessionGeneration",
    "runtimeBinding",
    "generatedAt",
    "context",
    "sections",
    "startup",
    "digest",
    "retention",
    "lastManagedDelivery",
];

/// What the startup record may claim: nothing, or a report of this very session.
fn startup(view: Option<&Value>, own: &str) -> bool {
    let startup = view.field("startup");
    let captured = startup.field("report");
    if only(startup, &["status", "reason", "report"]).is_none()
        || !one_of(startup.field("status"), &["unavailable", "captured"])
        || text(startup.field("reason"), 2000).is_none()
    {
        return false;
    }
    if startup.field("status").is_text("captured") {
        return report(captured, view.field("employeeId"))
            && captured.field("sessionId").is_text(own)
            && captured.field("sessionGeneration") == view.field("sessionGeneration")
            && captured.field("runtimeBinding") == view.field("runtimeBinding");
    }
    !(startup.field("status").is_text("unavailable") && captured.is_some())
}

/// Whether the office's answer is this session's own bounded context and nothing else.
fn valid_view(view: Option<&Value>, own: &str) -> bool {
    let delivery = view.field("lastManagedDelivery");
    only(view, &VIEW_KEYS).is_some()
        && optional_sha(view.field("runtimeBinding"))
        && text(view.field("employeeId"), 100).is_some_and(|id| !id.is_empty())
        && view.field("sessionId").is_text(own)
        && safe_count(view.field("sessionGeneration")).is_some_and(|generation| generation >= 1.0)
        && safe_count(view.field("generatedAt")).is_some()
        && text(view.field("context"), TEXT_LIMIT).is_some()
        && sections(view.field("sections"))
        && sha(view.field("digest"))
        && view.field("retention").is_text(RETENTION)
        && startup(view, own)
        && (delivery.is_none() || report(delivery, view.field("employeeId")))
}

fn success(data: Value) -> Value {
    object([("success", Value::Bool(true)), ("data", data)])
}

/// `reverie agent context`
pub(crate) fn context(deps: &mut Deps<'_>) -> u8 {
    let request = Request::get("/api/agent/context").bounded(512 * 1024, 5000);
    let Ok(response) = deps.api.request(deps.context, &request) else {
        return refused(deps);
    };
    let Some(data) = response
        .data()
        .filter(|_| response.status == 200 && response.success())
        .filter(|data| valid_view(Some(data), &deps.context.self_id))
    else {
        return refused(deps);
    };
    if deps.json {
        deps.io.out(&compact(&success(data.clone())));
    } else {
        deps.io.out(&display(data.field("context")));
    }
    exit::OK
}

/// The receipt, with only the fields this command vouches for.
fn receipt(data: Option<&Value>, own: &str, digest: &str, stage: &str) -> Option<Value> {
    let binding = data.field("runtimeBinding");
    let valid = as_object(data).is_some()
        && text(data.field("employeeId"), 100).is_some_and(|id| !id.is_empty())
        && data.field("sessionId").is_text(own)
        && safe_count(data.field("sessionGeneration")).is_some_and(|generation| generation >= 1.0)
        && data.field("digest").is_text(digest)
        && data.field("stage").is_text(stage)
        && safe_count(data.field("reportedAt")).is_some()
        && optional_sha(binding)
        && data.field("assurance").is_text(HARNESS)
        && data.field("retention").is_text(RETENTION);
    if !valid {
        return None;
    }
    let mut fields = vec![
        ("employeeId", data.field("employeeId")?.clone()),
        ("sessionId", data.field("sessionId")?.clone()),
        (
            "sessionGeneration",
            data.field("sessionGeneration")?.clone(),
        ),
    ];
    if let Some(binding) = binding {
        fields.push(("runtimeBinding", binding.clone()));
    }
    fields.extend([
        ("digest", string(digest)),
        ("stage", string(stage)),
        ("reportedAt", data.field("reportedAt")?.clone()),
        ("assurance", string(HARNESS)),
        ("retention", string(RETENTION)),
    ]);
    Some(object(fields))
}

/// `reverie agent context receipt --digest <sha256> --stage <stage>`
pub(crate) fn context_receipt(deps: &mut Deps<'_>, digest: &str, stage: &str) -> u8 {
    if !sha_text(digest) || !STAGES.contains(&stage) {
        return refused(deps);
    }
    let mut request = Request::new(Method::Post, "/api/agent/context/receipt").bounded(8192, 5000);
    request.body = Some(object([
        ("digest", string(digest)),
        ("stage", string(stage)),
    ]));
    let Ok(response) = deps.api.request(deps.context, &request) else {
        return refused(deps);
    };
    let selected = Some(&response)
        .filter(|response| response.status == 200 && response.success())
        .and_then(|response| receipt(response.data(), &deps.context.self_id, digest, stage));
    let Some(selected) = selected else {
        return refused(deps);
    };
    if deps.json {
        deps.io.out(&compact(&success(selected)));
    } else {
        deps.io
            .out("Managed input reported; this is not model-read proof.");
    }
    exit::OK
}

#[cfg(test)]
mod tests;
