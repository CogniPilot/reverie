//! The checked contents of `experts.json`, held as the console holds them in memory.
use super::{
    Error,
    check::{Checker, Issue, UNQUALIFIED_MODE, same},
    modes::Modes,
    records::{self, Version},
    rows::{Hire, Request, rows, text},
    schema::{self, string},
};
use reverie_contracts::js_json::{self, Object, Value};

const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// Nesting the console's schemas never reach. A deeper file is treated as damaged.
const MAX_DEPTH: usize = 128;

/// Hires against the owner's caps: `expertHireUsage` with nothing left out.
pub struct Usage {
    pub recent: usize,
    pub active: usize,
}

#[derive(Clone)]
pub struct State {
    pub(super) document: Object,
    pub(super) modes: Modes,
}

impl State {
    /// A state with no templates and the default settings, as the console starts without a file.
    pub(super) fn empty(modes: Modes) -> Self {
        let mut document = Object::default();
        document.set("version", Value::Number(2.0));
        document.set("templates", Value::Array(Vec::new()));
        let mut checker = Checker::default();
        let settings = schema::settings(&mut checker, Some(&Value::Object(Object::default())));
        document.set("settings", settings.unwrap_or(Value::Null));
        document.set("hires", Value::Array(Vec::new()));
        document.set("hireRequests", Value::Array(Vec::new()));
        Self { document, modes }
    }

    /// Read the file's bytes as the console's loader does: a version 1 state gains the legacy
    /// startup phase on every hire, and anything the version 2 schema refuses is damage.
    pub(super) fn parse(bytes: &[u8], modes: Modes) -> Result<Self, Error> {
        let raw = std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| js_json::parse(text, MAX_DEPTH).ok())
            .ok_or(Error::Damaged)?;
        let refused = |issue: Issue| {
            if issue.message == UNQUALIFIED_MODE {
                Error::UnqualifiedMode
            } else {
                Error::Damaged
            }
        };
        let upgraded = match checked(&modes, &raw, Version::One) {
            Ok(old) => Some(upgrade(old)),
            Err(issue) if issue.message == UNQUALIFIED_MODE => return Err(refused(issue)),
            Err(_) => None,
        };
        let document =
            checked(&modes, upgraded.as_ref().unwrap_or(&raw), Version::Two).map_err(refused)?;
        Ok(Self { document, modes })
    }

    /// Whether the console's schema accepts this state as it stands, as it checks before a write.
    pub(super) fn accepted(&self) -> bool {
        checked(
            &self.modes,
            &Value::Object(self.document.clone()),
            Version::Two,
        )
        .is_ok()
    }

    /// The file's text: `JSON.stringify(state, null, 2)`.
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut text = String::new();
        js_json::stringify_indented(&Value::Object(self.document.clone()), &mut text);
        text.into_bytes()
    }

    /// The whole state as compact JSON, for the console's hiring code and for `replace`.
    pub fn text(&self) -> String {
        let mut text = String::new();
        js_json::stringify(&Value::Object(self.document.clone()), &mut text);
        text
    }

    /// A state with this one's modes over the JSON object `text`, unchecked.
    pub(super) fn with_document(&self, text: &str) -> Option<Self> {
        match js_json::parse(text, MAX_DEPTH) {
            Ok(Value::Object(document)) => Some(Self {
                document,
                modes: self.modes.clone(),
            }),
            _ => None,
        }
    }

    pub fn templates(&self) -> &[Value] {
        rows(&self.document, "templates")
    }

    pub fn hires(&self) -> &[Value] {
        rows(&self.document, "hires")
    }

    pub fn settings(&self) -> &Value {
        self.document.get("settings").unwrap_or(&Value::Null)
    }

    pub(super) fn position(&self, id: &str) -> Option<usize> {
        self.templates().iter().position(
            |template| matches!(template, Value::Object(row) if schema::holds(row, "id", id)),
        )
    }

    pub fn template(&self, id: &str) -> Option<&Value> {
        self.position(id).map(|index| &self.templates()[index])
    }

    pub fn usage(&self, at: f64) -> Usage {
        let hires = Hire::all(&self.document);
        let requests = Request::all(&self.document);
        let reserved: Vec<f64> = requests
            .iter()
            .filter(|request| same(request.status, "approving"))
            .filter(|request| {
                !hires
                    .iter()
                    .any(|hire| Some(hire.id) == request.hire || hire.request == Some(request.id))
            })
            .filter_map(|request| request.reservation.as_ref().map(|reserved| reserved.at))
            .collect();
        Usage {
            recent: hires
                .iter()
                .filter(|hire| hire.hired_at > at - DAY_MS)
                .count()
                + reserved.iter().filter(|held| **held > at - DAY_MS).count(),
            active: hires.iter().filter(|hire| hire.active()).count() + reserved.len(),
        }
    }

    /// `GET /api/experts` for the primary owner, whose hires carry no owner. `live` says whether
    /// an active hire's session still exists.
    pub fn listing(&self, at: f64, live: impl Fn(&[u16]) -> bool) -> Value {
        let hires = self
            .hires()
            .iter()
            .filter_map(unscoped)
            .map(|hire| {
                let mut shown = hire.clone();
                if schema::holds(hire, "status", "active") {
                    let session = text(hire, "sessionId").unwrap_or_default();
                    shown.set("sessionLive", Value::Bool(live(session)));
                }
                Value::Object(shown)
            })
            .collect();
        let usage = self.usage(at);
        let cap = |key| match self.settings() {
            Value::Object(settings) => settings.get(key).cloned().unwrap_or(Value::Null),
            _ => Value::Null,
        };
        let mut limits = Object::default();
        limits.set("hiresLast24h", Value::Number(usage.recent as f64));
        limits.set("maxHiresPerDay", cap("maxHiresPerDay"));
        limits.set("active", Value::Number(usage.active as f64));
        limits.set("maxActive", cap("maxActive"));
        let mut data = Object::default();
        data.set("experts", Value::Array(self.templates().to_vec()));
        data.set("hires", Value::Array(hires));
        data.set("settings", self.settings().clone());
        // Each request reads the file again, so there is no cached state a failed write could leave stale.
        data.set("storageUncertain", Value::Bool(false));
        data.set("limits", Value::Object(limits));
        Value::Object(data)
    }

    /// `GET /api/experts/:id` for the primary owner.
    pub fn detail(&self, id: &str) -> Option<Value> {
        let expert = self.template(id)?.clone();
        let hires = self
            .hires()
            .iter()
            .filter_map(unscoped)
            .filter(|hire| schema::holds(hire, "templateId", id))
            .map(|hire| Value::Object(hire.clone()))
            .collect();
        let mut data = Object::default();
        data.set("expert", expert);
        data.set("hires", Value::Array(hires));
        Some(Value::Object(data))
    }
}

/// A hire of the primary owner's company: one recorded with no owner.
fn unscoped(hire: &Value) -> Option<&Object> {
    match hire {
        Value::Object(row) if row.get("owner").is_none() => Some(row),
        _ => None,
    }
}

fn checked(modes: &Modes, raw: &Value, version: Version) -> Result<Object, Issue> {
    let mut checker = Checker::default();
    let state = records::state(&mut checker, modes, Some(raw), version);
    checker.finish(state)
}

/// What the console's loader builds from a version 1 state before checking it as version 2.
fn upgrade(mut old: Object) -> Value {
    old.set("version", Value::Number(2.0));
    if let Some(Value::Array(hires)) = old.get_mut("hires") {
        for hire in hires {
            if let Value::Object(row) = hire {
                let mut startup = Object::default();
                startup.set("phase", string("legacy"));
                row.set("startup", Value::Object(startup));
            }
        }
    }
    Value::Object(old)
}
