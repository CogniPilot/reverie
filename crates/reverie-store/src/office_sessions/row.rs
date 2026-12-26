//! One session of the list, in the shape the console publishes. Every value comes from the
//! saved documents or the pane reading; what only a running console tracks is left out.
use crate::plan_allocations::object;
use reverie_contracts::js_json::{Object, Value};
use reverie_core::{
    office_sessions::{PaneView, Placement},
    terminal_pane::PaneExit,
};

const COLORS: [&str; 8] = [
    "default", "red", "orange", "yellow", "green", "blue", "purple", "pink",
];
const EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultracode"];
const ADVISORS: [&str; 3] = ["fable", "opus", "sonnet"];
/// The CLI whose own configuration object the console restores for a session of that mode.
pub(super) const MODE_CONFIGS: [(&str, &str); 7] = [
    ("codex", "codexConfig"),
    ("gemini", "geminiConfig"),
    ("antigravity", "antigravityConfig"),
    ("pi", "piConfig"),
    ("grok", "grokConfig"),
    ("deepseek", "deepSeekConfig"),
    ("omp", "ompConfig"),
];

pub(super) struct Live {
    pub(super) pid: i32,
    pub(super) exit: Option<PaneExit>,
    pub(super) now: f64,
    pub(super) worker_socket: bool,
}

pub(super) struct Facts<'a> {
    pub(super) id: &'a str,
    pub(super) saved: &'a Object,
    pub(super) mux: &'a Object,
    pub(super) launch_held: bool,
    pub(super) retired: bool,
}

pub(super) fn units<'a>(record: &'a Object, key: &str) -> Option<&'a [u16]> {
    match record.get(key) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

pub(super) fn is_text(record: &Object, key: &str, expected: &str) -> bool {
    units(record, key).is_some_and(|text| text.iter().copied().eq(expected.encode_utf16()))
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn flag(record: &Object, key: &str) -> bool {
    record.get(key) == Some(&Value::Bool(true))
}

/// A stored number JavaScript treats as set.
fn positive(record: &Object, key: &str) -> Option<f64> {
    match record.get(key) {
        Some(Value::Number(number)) if *number != 0.0 && !number.is_nan() => Some(*number),
        _ => None,
    }
}

pub(super) fn present<'a>(record: &'a Object, key: &str) -> Option<&'a Value> {
    record.get(key).filter(|value| **value != Value::Null)
}

/// The run mode of a terminal row; the console starts Claude when none was recorded.
pub(super) fn mode(mux: &Object) -> String {
    units(mux, "mode")
        .filter(|mode| !mode.is_empty())
        .map_or_else(|| "claude".to_owned(), String::from_utf16_lossy)
}

/// The saved name, else the terminal's name, else its tmux name.
pub(super) fn name(saved: Option<&Object>, mux: Option<&Object>) -> String {
    [(saved, "name"), (mux, "name"), (mux, "muxName")]
        .into_iter()
        .filter_map(|(record, key)| units(record?, key))
        .find(|name| !name.is_empty())
        .map(String::from_utf16_lossy)
        .unwrap_or_default()
}

/// A moved plan's source keeps its pane and its history. The console never lists it again.
pub(super) fn retired_plan_source(saved: &Object) -> bool {
    let docker = object(saved.get("docker"));
    units(saved, "nativePlanRetiredBy").is_some_and(|by| !by.is_empty())
        && is_text(saved, "status", "stopped")
        && saved.get("pid") == Some(&Value::Null)
        && flag(saved, "providerDispatchHeld")
        && flag(saved, "terminalInputHeld")
        && docker.is_some_and(|docker| {
            is_text(docker, "hostId", "boxed-runtime")
                && is_text(docker, "engine", "docker")
                && object(docker.get("continuation")).is_some()
        })
}

struct Draft<'a> {
    row: Object,
    facts: &'a Facts<'a>,
    mode: String,
}

impl Draft<'_> {
    fn put(&mut self, key: &str, value: Value) {
        self.row.set(key, value);
    }

    /// The terminal row's value, else the saved session's, when either holds one.
    fn placed(&self, key: &str) -> Option<&Value> {
        present(self.facts.mux, key).or_else(|| present(self.facts.saved, key))
    }

    /// A saved setting of the default's type, else the console's default.
    fn setting(&mut self, key: &str, default: Value) {
        let saved = self
            .facts
            .saved
            .get(key)
            .filter(|value| std::mem::discriminant(*value) == std::mem::discriminant(&default));
        let value = saved.cloned().unwrap_or(default);
        self.put(key, value);
    }

    /// A saved value the console publishes only when it holds one.
    fn optional(&mut self, key: &str, wanted: fn(&Value) -> bool) {
        if let Some(value) = self.facts.saved.get(key).filter(|value| wanted(value)) {
            self.put(key, value.clone());
        }
    }

    fn number(&self, key: &str) -> f64 {
        match self.row.get(key) {
            Some(Value::Number(number)) => *number,
            _ => 0.0,
        }
    }
}

fn is_object(value: &Value) -> bool {
    matches!(value, Value::Object(_))
}

fn is_filled_text(value: &Value) -> bool {
    matches!(value, Value::String(text) if !text.is_empty())
}

fn is_set_number(value: &Value) -> bool {
    matches!(value, Value::Number(number) if *number != 0.0 && !number.is_nan())
}

pub(super) fn build(facts: &Facts<'_>, live: &Live) -> Object {
    let mut draft = Draft {
        row: Object::default(),
        facts,
        mode: mode(facts.mux),
    };
    identity(&mut draft, live);
    settings(&mut draft);
    models(&mut draft);
    conversation(&mut draft);
    pane(&mut draft, live);
    holds(&mut draft);
    composites(&mut draft);
    if facts.retired {
        draft.put("retired", Value::Bool(true));
    }
    draft.row
}

fn identity(draft: &mut Draft<'_>, live: &Live) {
    let Facts { saved, mux, .. } = *draft.facts;
    draft.put("id", text(draft.facts.id));
    draft.put("pid", Value::Number(f64::from(live.pid)));
    draft.put("status", text("idle"));
    let directory = units(mux, "workingDir").or_else(|| units(saved, "workingDir"));
    draft.put(
        "workingDir",
        Value::String(directory.unwrap_or_default().to_vec()),
    );
    for key in ["remote", "docker", "owner"] {
        if let Some(value) = draft.placed(key).cloned() {
            draft.put(key, value);
        }
    }
    draft.optional("parentSessionId", is_filled_text);
    let created = positive(mux, "createdAt")
        .or_else(|| positive(saved, "createdAt"))
        .unwrap_or(live.now);
    draft.put("createdAt", Value::Number(created));
    let active = positive(saved, "lastActivityAt").unwrap_or(live.now);
    draft.put("lastActivityAt", Value::Number(active));
    draft.put("name", text(&name(Some(saved), Some(mux))));
    draft.optional("nameSource", is_filled_text);
    let mode = text(&draft.mode);
    draft.put("mode", mode);
}

fn settings(draft: &mut Draft<'_>) {
    draft.optional("subscriptionProfile", is_object);
    draft.setting("runtimeThreads", Value::Object(Object::default()));
    draft.setting("autoClearEnabled", Value::Bool(false));
    draft.setting("autoClearThreshold", Value::Number(140_000.0));
    draft.setting("autoCompactEnabled", Value::Bool(false));
    draft.setting("autoCompactThreshold", Value::Number(110_000.0));
    draft.setting("autoCompactPrompt", Value::String(Vec::new()));
    draft.setting("autoResumeEnabled", Value::Bool(false));
    draft.optional("autoResumeAt", is_set_number);
    draft.optional("promptCache", is_object);
    if let Some(exporter) = present(draft.facts.mux, "statusLine").cloned() {
        draft.put("statusLineExporter", exporter);
    }
    draft.setting("imageWatcherEnabled", Value::Bool(false));
    if flag(draft.facts.saved, "pinned") {
        draft.put("pinned", Value::Bool(true));
        draft.optional("pinnedAt", is_set_number);
    }
    for key in ["totalCost", "inputTokens", "outputTokens"] {
        draft.setting(key, Value::Number(0.0));
    }
    draft.setting("niceEnabled", Value::Bool(false));
    draft.setting("niceValue", Value::Number(10.0));
    let color = COLORS
        .into_iter()
        .find(|color| is_text(draft.facts.saved, "color", color))
        .unwrap_or("default");
    draft.put("color", text(color));
    draft.setting("flickerFilterEnabled", Value::Bool(false));
}

fn models(draft: &mut Draft<'_>) {
    let saved = draft.facts.saved;
    draft.optional("openCodeConfig", is_object);
    if let Some((_, key)) = MODE_CONFIGS.iter().find(|(mode, _)| *mode == draft.mode) {
        draft.optional(key, is_object);
    }
    if EFFORTS
        .into_iter()
        .any(|effort| is_text(saved, "effort", effort))
    {
        draft.optional("effort", is_filled_text);
    }
    if draft.mode == "claude" {
        draft.optional("model", is_filled_text);
    }
    if units(saved, "advisorModel").is_some_and(advisor_model) {
        draft.optional("advisorModel", is_filled_text);
    }
    // The saved bookkeeping also names environment keys and a directory; only the choice is public.
    let custom = object(saved.get("__customModel")).or_else(|| object(saved.get("customModel")));
    if let Some(custom) = custom
        && units(custom, "endpointId").is_some()
        && units(custom, "modelId").is_some()
    {
        let mut choice = Object::default();
        for key in ["endpointId", "modelId", "label"] {
            if let Some(value) = units(custom, key) {
                choice.set(key, Value::String(value.to_vec()));
            }
        }
        draft.put("customModel", Value::Object(choice));
    }
    draft.optional("displayModel", is_object);
}

/// `fable`, `opus`, `sonnet` or a full model ID in one of those families, as the console accepts.
fn advisor_model(model: &[u16]) -> bool {
    let Ok(model) = String::from_utf16(model) else {
        return false;
    };
    if model.len() > 64 {
        return false;
    }
    if ADVISORS.contains(&model.as_str()) {
        return true;
    }
    let mut parts = model.split('-');
    parts.next() == Some("claude")
        && parts
            .next()
            .is_some_and(|family| ADVISORS.contains(&family))
        && {
            let rest = parts.collect::<Vec<_>>();
            !rest.is_empty()
                && rest.iter().all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                })
        }
}

fn conversation(draft: &mut Draft<'_>) {
    let saved = draft.facts.saved;
    draft.optional("lastSubmitAt", is_set_number);
    let chain = match saved.get("claudeSessionChain") {
        Some(Value::Array(chain))
            if !chain.is_empty() && chain.iter().all(|id| matches!(id, Value::String(_))) =>
        {
            chain.as_slice()
        }
        _ => &[],
    };
    if !chain.is_empty() {
        draft.put("claudeSessionChain", Value::Array(chain.to_vec()));
    }
    let pending = draft.mode == "claude"
        && present(draft.facts.mux, "remote").is_none()
        && present(saved, "remote").is_none()
        && flag(saved, "claudeSessionIdPending");
    if pending {
        draft.put("claudeSessionIdPending", Value::Bool(true));
        draft.put("claudeSessionId", Value::Null);
        return;
    }
    let resumed = ["ompConfig", "codexConfig"].into_iter().find_map(|key| {
        let config = object(draft.row.get(key))?;
        units(config, "resumeSessionId").filter(|id| !id.is_empty())
    });
    let conversation = match (chain.last(), resumed) {
        (Some(last), _) => last.clone(),
        (None, Some(resumed)) => Value::String(resumed.to_vec()),
        (None, None) => text(draft.facts.id),
    };
    draft.put("claudeSessionId", conversation);
}

fn placement(draft: &Draft<'_>, live: &Live) -> (Placement, bool) {
    let docker = draft.placed("docker");
    let continuation =
        object(docker).is_some_and(|docker| object(docker.get("continuation")).is_some());
    let boxed = continuation
        && object(docker).is_some_and(|docker| docker.get("owned") == Some(&Value::Bool(false)));
    let placement = Placement {
        docker: docker.is_some(),
        docker_continuation: continuation,
        remote: draft.placed("remote").is_some(),
        worker_socket: live.worker_socket,
        discovered: flag(draft.facts.mux, "discovered"),
        viewer_hold: flag(draft.facts.saved, "viewerInputHeld"),
    };
    (placement, boxed)
}

fn pane(draft: &mut Draft<'_>, live: &Live) {
    let (placement, boxed) = placement(draft, live);
    let view = PaneView::observe(placement, Some(live.pid), live.exit);
    if let Some(exit) = view.exit {
        let mut record = Object::default();
        if let Some(status) = exit.status {
            record.set("status", Value::Number(status));
        }
        if let Some(signal) = exit.signal {
            record.set("signal", Value::Number(signal));
        }
        record.set("at", Value::Number(exit.at));
        draft.put("paneExit", Value::Object(record));
    }
    draft.put("runtimeHealth", text(view.health));
    draft.put("runtimeHealthScope", text(view.health_scope));
    let worker =
        placement.worker_socket && !placement.docker && !placement.remote && !placement.discovered;
    draft.put("workerViewerReconnect", Value::Bool(boxed || worker));
    draft.put("viewerInputHeld", Value::Bool(view.viewer_input_held));
    draft.put(
        "viewerInspectionRequested",
        Value::Bool(view.viewer_inspection_requested),
    );
    draft.put("viewerHealth", text(view.viewer_health));
    if placement.docker_continuation {
        // The private provider view belongs to the console process that established it.
        draft.put("dockerProviderViewCurrent", Value::Bool(false));
    }
}

/// The saved denial only. A pane observation that admits input while a launch denial stands
/// is the provider-hold route's answer for one session.
fn holds(draft: &mut Draft<'_>) {
    let kind = if flag(draft.facts.saved, "providerDispatchHeld") {
        Some("intrinsic")
    } else if draft.facts.launch_held {
        Some("loaded-intent")
    } else {
        None
    };
    draft.put("providerDispatchHeld", Value::Bool(kind.is_some()));
    draft.put("providerDispatchHoldKind", kind.map_or(Value::Null, text));
    draft.put("providerInputHeld", Value::Bool(kind.is_some()));
    draft.put("providerPresence", Value::Null);
    if flag(draft.facts.saved, "terminalInputHeld") {
        draft.put("terminalInputHeld", Value::Bool(true));
    }
}

fn composites(draft: &mut Draft<'_>) {
    let (input, output) = (draft.number("inputTokens"), draft.number("outputTokens"));
    let mut tokens = Object::default();
    tokens.set("input", Value::Number(input));
    tokens.set("output", Value::Number(output));
    tokens.set("total", Value::Number(input + output));
    draft.put("tokens", Value::Object(tokens));
    for (key, parts) in [
        (
            "autoClear",
            [
                ("enabled", "autoClearEnabled"),
                ("threshold", "autoClearThreshold"),
            ],
        ),
        (
            "nice",
            [("enabled", "niceEnabled"), ("niceValue", "niceValue")],
        ),
    ] {
        let mut record = Object::default();
        for (name, source) in parts {
            if let Some(value) = draft.row.get(source).cloned() {
                record.set(name, value);
            }
        }
        draft.put(key, Value::Object(record));
    }
}
