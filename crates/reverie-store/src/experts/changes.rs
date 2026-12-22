//! The owner's changes to templates and hiring settings, with the console's checks and refusals.
use super::{
    Refusal, State,
    check::{Checker, Issue, control, same},
    credential,
    file::MAX_TEMPLATES,
    rows::Hire,
    schema::{self, slug, string},
};
use reverie_contracts::js_json::{Object, Value};
use reverie_core::chat_message::trim;
use sha2::{Digest, Sha256};

const NO_TEMPLATE: &str = "No such expert template";

/// `${path}: ${message}` for the first issue, with `body` for the value itself.
fn worded(issue: Issue) -> Refusal {
    let field = if issue.path.is_empty() {
        "body"
    } else {
        &issue.path
    };
    Refusal::invalid(format!("{field}: {}", issue.message))
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn listed<'a>(settings: &'a Object, key: &str) -> &'a [Value] {
    match settings.get(key) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

fn lists(settings: &Object, key: &str, id: &str) -> bool {
    listed(settings, key)
        .iter()
        .any(|item| matches!(item, Value::String(units) if same(units, id)))
}

/// A saved template and what its audit record says of it.
pub struct SavedTemplate {
    pub expert: Value,
    pub created: bool,
    /// The persona's SHA-256, so the audit log never holds the persona itself.
    pub persona_sha256: String,
}

/// Checked hiring settings: `parseExpertSettings`, with repeated delegates listed once.
pub struct Settings(Object);

impl Settings {
    /// What `PUT /api/experts-settings` accepts: valid settings with no text that looks like a credential.
    pub fn from_owner(body: Option<&Value>) -> Result<Self, Refusal> {
        let settings = Self::parse(body)?;
        match credential::find(&Value::Object(settings.0.clone()), "") {
            Some(path) => Err(Refusal::invalid(format!("{path}: looks like a credential"))),
            None => Ok(settings),
        }
    }

    pub(super) fn parse(body: Option<&Value>) -> Result<Self, Refusal> {
        let mut checker = Checker::default();
        let checked = schema::settings(&mut checker, body);
        let Value::Object(mut settings) = checker.finish(checked).map_err(worded)? else {
            return Err(Refusal::invalid("body: Invalid input"));
        };
        for key in ["hireDelegates", "hireEmployeeDelegates"] {
            let once = unique(listed(&settings, key));
            settings.set(key, Value::Array(once));
        }
        Ok(Self(settings))
    }

    pub fn value(&self) -> Value {
        Value::Object(self.0.clone())
    }
}

/// The body of `PATCH /api/experts-settings/hiring-limits`: the caps the caller read and the caps it wants.
pub struct Limits {
    expected: Object,
    limits: Object,
}

fn caps(checker: &mut Checker, value: Option<&Value>) -> Option<Value> {
    let from = checker.object(value)?;
    let mut to = Object::default();
    checker.field(from, &mut to, "maxHiresPerDay", |checker, value| {
        checker.count(value, 0, 20)
    });
    checker.field(from, &mut to, "maxActive", |checker, value| {
        checker.count(value, 0, 50)
    });
    checker.strict(from, &["maxHiresPerDay", "maxActive"]);
    Some(Value::Object(to))
}

fn part(mut body: Object, key: &str) -> Option<Object> {
    match body.remove_named(key) {
        Some(Value::Object(part)) => Some(part),
        _ => None,
    }
}

impl Limits {
    /// A refusal carries zod's message alone, as the console's body parser reports it.
    pub fn parse(body: Option<&Value>) -> Result<Self, Refusal> {
        let mut checker = Checker::default();
        let checked = checker.object(body).map(|from| {
            let mut to = Object::default();
            checker.field(from, &mut to, "expected", caps);
            checker.field(from, &mut to, "limits", caps);
            checker.strict(from, &["expected", "limits"]);
            to
        });
        let body = checker
            .finish(checked)
            .map_err(|issue| Refusal::invalid(issue.message))?;
        match (part(body.clone(), "expected"), part(body, "limits")) {
            (Some(expected), Some(limits)) => Ok(Self { expected, limits }),
            _ => Err(Refusal::invalid("Invalid input")),
        }
    }

    /// The new caps, as the audit record holds them.
    pub fn detail(&self) -> Value {
        Value::Object(self.limits.clone())
    }
}

/// The body of `PUT /api/company/employees/:id/hiring-permission`.
pub struct PermissionChange {
    expected_session: Vec<u16>,
    pub expected: bool,
    pub enabled: bool,
}

impl PermissionChange {
    /// A refusal carries zod's message alone, as the console's body parser reports it.
    pub fn parse(body: Option<&Value>) -> Result<Self, Refusal> {
        let mut checker = Checker::default();
        let checked = checker.object(body).map(|from| {
            let mut to = Object::default();
            checker.field(from, &mut to, "expectedSessionId", |checker, value| {
                let text = checker.text(value)?;
                checker.length(text, 1, 100);
                Some(Value::String(text.to_vec()))
            });
            checker.field(from, &mut to, "expected", Checker::boolean);
            checker.field(from, &mut to, "enabled", Checker::boolean);
            checker.strict(from, &["expectedSessionId", "expected", "enabled"]);
            to
        });
        let body = checker
            .finish(checked)
            .map_err(|issue| Refusal::invalid(issue.message))?;
        let flag = |key| matches!(body.get(key), Some(Value::Bool(true)));
        let session = match body.get("expectedSessionId") {
            Some(Value::String(units)) => units.clone(),
            _ => Vec::new(),
        };
        Ok(Self {
            expected_session: session,
            expected: flag("expected"),
            enabled: flag("enabled"),
        })
    }

    /// Whether the caller read the employee at this session.
    pub fn expects(&self, session: &str) -> bool {
        same(&self.expected_session, session)
    }
}

/// The console's `flat`: each run of control characters and line breaks becomes one space, the
/// ends are trimmed, and the text is cut to 100 units.
fn flat(text: &[u16]) -> String {
    let mut plain: Vec<u16> = Vec::with_capacity(text.len());
    let mut hidden = false;
    for unit in text.iter().copied() {
        if !control(unit) {
            plain.push(unit);
        } else if !hidden {
            plain.push(0x20);
        }
        hidden = control(unit);
    }
    let shown = trim(&plain);
    String::from_utf16_lossy(&shown[..shown.len().min(100)])
}

/// The items in order, each once: `[...new Set(items)]`.
fn unique(items: &[Value]) -> Vec<Value> {
    let mut once: Vec<Value> = Vec::new();
    for item in items {
        if !once.contains(item) {
            once.push(item.clone());
        }
    }
    once
}

impl State {
    fn settings_object(&self) -> Object {
        match self.settings() {
            Value::Object(settings) => settings.clone(),
            _ => Object::default(),
        }
    }

    fn templates_mut(&mut self) -> Option<&mut Vec<Value>> {
        match self.document.get_mut("templates") {
            Some(Value::Array(templates)) => Some(templates),
            _ => None,
        }
    }

    /// `parseExpertTemplate`: the body checked for `id`, stamped, with its key order.
    pub(super) fn parsed_template(
        &self,
        id: &str,
        body: Option<&Value>,
        now: f64,
    ) -> Result<Object, Refusal> {
        if !slug(&units(id)) {
            return Err(Refusal::invalid(
                "An expert id is lowercase letters, digits, - or _ (64 at most)",
            ));
        }
        let mut checker = Checker::default();
        let checked = schema::template_body(&mut checker, &self.modes, body);
        let mut body = checker.finish(checked).map_err(worded)?;
        let named = body.remove_named("id");
        if named.is_some_and(|named| named != string(id)) {
            return Err(Refusal::invalid("The id in the body differs from the path"));
        }
        if let Some(path) = credential::find(&Value::Object(body.clone()), "") {
            return Err(Refusal::invalid(format!(
                "{path}: looks like a credential; templates hold names only, never secrets"
            )));
        }
        let created = match self.template(id) {
            Some(Value::Object(previous)) => previous.get("createdAt").cloned(),
            _ => None,
        };
        let mut template = Object::default();
        template.set("id", string(id));
        for (key, value) in body.into_entries() {
            template.insert(key, value);
        }
        template.set("createdAt", created.unwrap_or(Value::Number(now)));
        template.set("updatedAt", Value::Number(now));
        Ok(template)
    }

    /// Add one seed template unless its id is taken or its body is refused.
    pub(super) fn seed(&mut self, id: &str, body: &Value, now: f64) {
        if self.position(id).is_some() {
            return;
        }
        if let Ok(template) = self.parsed_template(id, Some(body), now)
            && let Some(templates) = self.templates_mut()
        {
            templates.push(Value::Object(template));
        }
    }

    /// `PUT /api/experts/:id`. `room_exists` answers for each room the template names.
    pub fn put_template(
        &mut self,
        id: &str,
        body: Option<&Value>,
        now: f64,
        mut room_exists: impl FnMut(&[u16]) -> Result<bool, Refusal>,
    ) -> Result<SavedTemplate, Refusal> {
        let index = self.position(id);
        let template = self.parsed_template(id, body, now)?;
        for room in listed(&template, "rooms") {
            let Value::String(room) = room else { continue };
            if !room_exists(room)? {
                return Err(Refusal::invalid(format!(
                    "rooms: no room with id \"{}\"",
                    flat(room)
                )));
            }
        }
        if index.is_none() && self.templates().len() >= MAX_TEMPLATES {
            return Err(Refusal::new(
                409,
                format!("At most {MAX_TEMPLATES} expert templates"),
            ));
        }
        let persona = match template.get("persona") {
            Some(Value::String(persona)) => String::from_utf16_lossy(persona),
            _ => String::new(),
        };
        let expert = Value::Object(template);
        let templates = self
            .templates_mut()
            .ok_or(Refusal::new(503, "Expert templates are not loaded"))?;
        match index {
            Some(index) => templates[index] = expert.clone(),
            None => templates.push(expert.clone()),
        }
        Ok(SavedTemplate {
            expert,
            created: index.is_none(),
            persona_sha256: hex(&Sha256::digest(persona.as_bytes())),
        })
    }

    /// `DELETE /api/experts/:id`.
    pub fn remove_template(&mut self, id: &str) -> Result<(), Refusal> {
        let index = self.position(id).ok_or(Refusal::new(404, NO_TEMPLATE))?;
        let template = units(id);
        if Hire::all(&self.document)
            .iter()
            .any(|hire| hire.template == template && hire.active())
        {
            return Err(Refusal::new(
                409,
                "Retire the active hires of this template first",
            ));
        }
        if let Some(templates) = self.templates_mut() {
            templates.remove(index);
        }
        Ok(())
    }

    /// `PUT /api/experts-settings`: the settings become exactly what the owner sent.
    pub fn replace_settings(&mut self, settings: &Settings) -> Value {
        self.document.set("settings", settings.value());
        settings.value()
    }

    /// `PATCH /api/experts-settings/hiring-limits`: new caps, when the caps are still the ones the caller read.
    pub fn change_limits(&mut self, selected: &Limits) -> Result<Value, Refusal> {
        let mut settings = self.settings_object();
        let stale = ["maxHiresPerDay", "maxActive"]
            .iter()
            .any(|key| !same_number(settings.get(key), selected.expected.get(key)));
        if stale {
            return Err(Refusal::new(
                409,
                "Hiring limits changed; refresh before saving",
            ));
        }
        for (key, value) in selected.limits.entries() {
            settings.insert(key.clone(), value.clone());
        }
        let settings = Settings::parse(Some(&Value::Object(settings)))?;
        Ok(self.replace_settings(&settings))
    }

    /// Whether `employee`, whose current session is `session`, may hire, and by which grant:
    /// its own (`employee`), or an older one given to the session (`legacy-session`).
    pub fn hiring_permission(&self, employee: &str, session: &str) -> (bool, &'static str) {
        let settings = self.settings_object();
        if lists(&settings, "hireEmployeeDelegates", employee) {
            (true, "employee")
        } else if lists(&settings, "hireDelegates", session) {
            (true, "legacy-session")
        } else {
            (false, "none")
        }
    }

    /// `PUT /api/company/employees/:id/hiring-permission`: grant or withdraw the employee's own
    /// permission, and drop the older grant to its current session either way.
    pub fn set_hiring_permission(
        &mut self,
        employee: &str,
        session: &str,
        change: &PermissionChange,
    ) -> Result<(), Refusal> {
        if self.hiring_permission(employee, session).0 != change.expected {
            return Err(Refusal::new(
                409,
                "Hiring permission changed; refresh before saving",
            ));
        }
        let mut settings = self.settings_object();
        let own = string(employee);
        let mut delegates = unique(listed(&settings, "hireDelegates"));
        delegates.retain(|item| *item != string(session));
        let mut employees = unique(listed(&settings, "hireEmployeeDelegates"));
        if !change.enabled {
            employees.retain(|item| *item != own);
        } else if !employees.contains(&own) {
            employees.push(own);
        }
        settings.set("hireDelegates", Value::Array(delegates));
        settings.set("hireEmployeeDelegates", Value::Array(employees));
        let settings = Settings::parse(Some(&Value::Object(settings)))?;
        self.replace_settings(&settings);
        Ok(())
    }
}

fn same_number(left: Option<&Value>, right: Option<&Value>) -> bool {
    matches!((left, right), (Some(Value::Number(left)), Some(Value::Number(right))) if left == right)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
