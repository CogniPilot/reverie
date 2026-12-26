//! Run-summary state and its existing browser projection.
use napi::bindgen_prelude::Utf16String;
use reverie_contracts::js_json::{self, Object, Value};
use std::collections::VecDeque;

const EVENT_LIMIT: usize = 1000;
const RETAINED_EVENTS: usize = 800;
const TOKEN_INTERVAL: f64 = 50_000.0;

pub(super) struct Timeline {
    id: Vec<u16>,
    name: Vec<u16>,
    started: f64,
    updated: f64,
    events: VecDeque<Value>,
    activity: Activity,
    tokens: Tokens,
    errors: u32,
}

struct Activity {
    working: bool,
    since: f64,
    active: f64,
    idle: f64,
    last_idle: Option<f64>,
    last_working: Option<f64>,
}

#[derive(Default)]
struct Tokens {
    used: f64,
    peak: f64,
    milestone: f64,
}

impl Activity {
    fn subtotal(&mut self) -> &mut f64 {
        if self.working {
            &mut self.active
        } else {
            &mut self.idle
        }
    }

    fn observe(&mut self, working: bool, now: f64) {
        if self.working != working {
            let elapsed = now - self.since;
            *self.subtotal() += elapsed;
        }
        self.working = working;
        self.since = now;
        if working {
            self.last_working = Some(now);
        } else {
            self.last_idle = Some(now);
        }
    }

    fn times(&self, now: f64) -> (Value, Value) {
        let elapsed = now - self.since;
        let (active, idle) = if self.working {
            (self.active + elapsed, self.idle)
        } else {
            (self.active, self.idle + elapsed)
        };
        (Value::Number(active), Value::Number(idle))
    }
}

impl Timeline {
    pub(super) fn new(id: Vec<u16>, name: Vec<u16>, now: f64) -> Self {
        Self {
            id,
            name,
            started: now,
            updated: now,
            events: VecDeque::new(),
            activity: Activity {
                working: false,
                since: now,
                active: 0.0,
                idle: 0.0,
                last_idle: None,
                last_working: None,
            },
            tokens: Tokens::default(),
            errors: 0,
        }
    }

    pub(super) fn rename(&mut self, name: Vec<u16>) {
        self.name = name;
    }

    pub(super) fn recent(&self, count: usize) -> Vec<Value> {
        self.events
            .iter()
            .skip(self.events.len().saturating_sub(count))
            .cloned()
            .collect()
    }

    pub(super) fn view(&self, now: f64) -> Value {
        let (active, idle) = self.activity.times(now);
        let stats = object([
            ("totalTokensUsed", Value::Number(self.tokens.used)),
            ("peakTokens", Value::Number(self.tokens.peak)),
            ("totalTimeActiveMs", active),
            ("totalTimeIdleMs", idle),
            ("errorCount", Value::Number(f64::from(self.errors))),
            ("warningCount", Value::Number(0.0)),
            (
                "lastIdleAt",
                self.activity.last_idle.map_or(Value::Null, Value::Number),
            ),
            (
                "lastWorkingAt",
                self.activity
                    .last_working
                    .map_or(Value::Null, Value::Number),
            ),
        ]);
        Value::Object(object([
            ("sessionId", Value::String(self.id.clone())),
            ("sessionName", Value::String(self.name.clone())),
            ("startedAt", Value::Number(self.started)),
            ("lastUpdatedAt", Value::Number(self.updated)),
            ("events", Value::Array(self.recent(self.events.len()))),
            ("stats", Value::Object(stats)),
        ]))
    }

    pub(super) fn activity(&mut self, working: bool, now: f64) -> Result<(), String> {
        self.activity.observe(working, now);
        if working {
            return self.event(
                now,
                "working_detected",
                "info",
                units("Claude is working"),
                None,
                None,
            );
        }
        let metadata = object([("activeTimeMs", Value::Number(self.activity.active))]);
        self.event(
            now,
            "idle_detected",
            "success",
            units("Claude is idle"),
            None,
            Some(metadata),
        )
    }

    pub(super) fn tokens(&mut self, input: f64, output: f64, now: f64) -> Result<(), String> {
        let total = input + output;
        self.tokens.used = total;
        self.tokens.peak = self.tokens.peak.max(total);
        let milestone = (total / TOKEN_INTERVAL).floor() * TOKEN_INTERVAL;
        if !milestone.is_finite() || milestone <= self.tokens.milestone {
            return Ok(());
        }
        self.tokens.milestone = milestone;
        self.event(
            now,
            "token_milestone",
            "info",
            units(&format!("Token milestone: {}", format_tokens(milestone))),
            Some(units(&format!(
                "Input: {}, Output: {}",
                format_tokens(input),
                format_tokens(output)
            ))),
            Some(object([
                ("total", Value::Number(total)),
                ("input", Value::Number(input)),
                ("output", Value::Number(output)),
            ])),
        )
    }

    pub(super) fn maintenance(
        &mut self,
        compact: bool,
        tokens: f64,
        threshold: f64,
        now: f64,
    ) -> Result<(), String> {
        let (kind, title) = if compact {
            ("auto_compact", "Auto-compact triggered")
        } else {
            ("auto_clear", "Auto-clear triggered")
        };
        self.event(
            now,
            kind,
            "warning",
            units(title),
            Some(units(&format!(
                "Tokens: {} / Threshold: {}",
                format_tokens(tokens),
                format_tokens(threshold)
            ))),
            Some(object([
                ("tokens", Value::Number(tokens)),
                ("threshold", Value::Number(threshold)),
            ])),
        )
    }

    pub(super) fn start(
        &mut self,
        mode: Vec<u16>,
        directory: Vec<u16>,
        now: f64,
    ) -> Result<(), String> {
        let details = "Mode: "
            .encode_utf16()
            .chain(mode.iter().copied())
            .chain(", Dir: ".encode_utf16())
            .chain(directory.iter().copied())
            .collect();
        let metadata = object([
            ("mode", Value::String(mode)),
            ("workingDir", Value::String(directory)),
        ]);
        self.event(
            now,
            "session_started",
            "success",
            units("Session started"),
            Some(details),
            Some(metadata),
        )
    }

    pub(super) fn stop(&mut self, now: f64) -> Result<(), String> {
        let elapsed = now - self.activity.since;
        *self.activity.subtotal() += elapsed;
        let duration = format_duration(now - self.started);
        self.event(
            now,
            "session_stopped",
            "info",
            units("Session stopped"),
            Some(units(&duration)),
            None,
        )
    }

    pub(super) fn error(
        &mut self,
        title: Vec<u16>,
        details: Option<Vec<u16>>,
        now: f64,
    ) -> Result<(), String> {
        self.errors = self.errors.saturating_add(1);
        self.event(now, "error", "error", title, details, None)
    }

    pub(super) fn hook(
        &mut self,
        event: &[u16],
        details: Option<Vec<u16>>,
        metadata: Object,
        now: f64,
    ) -> Result<(), String> {
        let severity = if event.iter().copied().eq("stop".encode_utf16()) {
            "warning"
        } else {
            "info"
        };
        let title = "Hook: "
            .encode_utf16()
            .chain(event.iter().copied())
            .collect();
        self.event(now, "hook_event", severity, title, details, Some(metadata))
    }

    fn event(
        &mut self,
        now: f64,
        kind: &str,
        severity: &str,
        title: Vec<u16>,
        details: Option<Vec<u16>>,
        metadata: Option<Object>,
    ) -> Result<(), String> {
        let id = crate::random_identifier().map_err(|error| error.to_string())?;
        let mut event = object([
            ("id", Value::String(units(&id))),
            ("timestamp", Value::Number(now)),
            ("type", Value::String(units(kind))),
            ("severity", Value::String(units(severity))),
            ("title", Value::String(title)),
        ]);
        if let Some(details) = details {
            event.set("details", Value::String(details));
        }
        if let Some(metadata) = metadata {
            event.set("metadata", Value::Object(metadata));
        }
        self.events.push_back(Value::Object(event));
        self.updated = now;
        if self.events.len() > EVENT_LIMIT {
            self.events.drain(..self.events.len() - RETAINED_EVENTS);
        }
        Ok(())
    }
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Object {
    let mut result = Object::default();
    for (key, value) in entries {
        result.set(key, value);
    }
    result
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub(super) fn utf16(text: Option<Utf16String>) -> Option<Vec<u16>> {
    text.map(|value| value.to_vec())
}

fn format_tokens(tokens: f64) -> String {
    let (scaled, suffix) = if tokens >= 1_000_000.0 {
        (tokens / 1_000_000.0, "M")
    } else if tokens >= 1_000.0 {
        (tokens / 1_000.0, "k")
    } else {
        let mut raw = String::new();
        js_json::number(tokens, &mut raw);
        return raw;
    };
    // At one decimal, exactly representable halfway values end in .25 or .75.
    // JavaScript rounds toward the larger positive value, including .25 ties.
    let fraction = scaled.fract();
    if fraction == 0.25 {
        return format!("{:.1}{suffix}", scaled + 0.05);
    }
    format!("{scaled:.1}{suffix}")
}

fn format_duration(ms: f64) -> String {
    let seconds = (ms / 1_000.0).floor();
    let minutes = (seconds / 60.0).floor();
    let hours = (minutes / 60.0).floor();
    if hours >= 1.0 {
        format!("Duration: {hours:.0}h {:.0}m", minutes % 60.0)
    } else if minutes >= 1.0 {
        format!("Duration: {minutes:.0}m {:.0}s", seconds % 60.0)
    } else {
        format!("Duration: {seconds:.0}s")
    }
}
