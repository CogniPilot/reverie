//! The checks of the console's zod schemas, in zod's order and with the wording of its first issue.
use super::modes::{Mode, Modes};
use reverie_contracts::js_json::{Object, Value, array_index};
use reverie_core::chat_message::trim;

/// Why a value was refused: the dotted path of the first issue and its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Issue {
    pub(super) path: String,
    pub(super) message: String,
}

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
pub(super) const UNQUALIFIED_MODE: &str = "This Office cannot check a custom CLI mode yet";

/// Collects the first issue. A check that fails returns no value, or the value it was given when
/// zod would go on to later checks; either way the caller's result is refused.
#[derive(Default)]
pub(super) struct Checker {
    path: Vec<String>,
    first: Option<Issue>,
}

impl Checker {
    pub(super) fn within<T>(&mut self, key: &str, check: impl FnOnce(&mut Self) -> T) -> T {
        self.path.push(key.to_owned());
        let result = check(self);
        self.path.pop();
        result
    }

    pub(super) fn issue(&mut self, message: impl Into<String>) {
        if self.first.is_none() {
            self.first = Some(Issue {
                path: self.path.join("."),
                message: message.into(),
            });
        }
    }

    pub(super) fn failed(&self) -> bool {
        self.first.is_some()
    }

    pub(super) fn finish<T>(self, value: Option<T>) -> Result<T, Issue> {
        match (self.first, value) {
            (None, Some(value)) => Ok(value),
            (Some(issue), _) => Err(issue),
            (None, None) => Err(Issue {
                path: String::new(),
                message: "Invalid input".into(),
            }),
        }
    }

    fn expected(&mut self, kind: &str, value: Option<&Value>) {
        let received = match value {
            None => "undefined",
            Some(Value::Null) => "null",
            Some(Value::Bool(_)) => "boolean",
            Some(Value::Number(number)) if number.is_nan() => "NaN",
            Some(Value::Number(_)) => "number",
            Some(Value::String(_)) => "string",
            Some(Value::Array(_)) => "array",
            Some(Value::Object(_)) => "object",
        };
        self.issue(format!(
            "Invalid input: expected {kind}, received {received}"
        ));
    }

    pub(super) fn object<'v>(&mut self, value: Option<&'v Value>) -> Option<&'v Object> {
        match value {
            Some(Value::Object(object)) => Some(object),
            other => {
                self.expected("object", other);
                None
            }
        }
    }

    pub(super) fn text<'v>(&mut self, value: Option<&'v Value>) -> Option<&'v [u16]> {
        match value {
            Some(Value::String(units)) => Some(units),
            other => {
                self.expected("string", other);
                None
            }
        }
    }

    /// `z.number()`: a JSON number that did not overflow to infinity.
    pub(super) fn number(&mut self, value: Option<&Value>) -> Option<f64> {
        match value {
            Some(Value::Number(number)) if number.is_finite() => Some(*number),
            other => {
                self.expected("number", other);
                None
            }
        }
    }

    pub(super) fn boolean(&mut self, value: Option<&Value>) -> Option<Value> {
        match value {
            Some(Value::Bool(flag)) => Some(Value::Bool(*flag)),
            other => {
                self.expected("boolean", other);
                None
            }
        }
    }

    /// `.min(least).max(most)` on a string, counted in UTF-16 units as JavaScript counts.
    pub(super) fn length(&mut self, text: &[u16], least: usize, most: usize) {
        if text.len() < least {
            self.issue(format!(
                "Too small: expected string to have >={least} characters"
            ));
        }
        if text.len() > most {
            self.issue(format!(
                "Too big: expected string to have <={most} characters"
            ));
        }
    }

    /// `.int()`: a whole number in the safe integer range. A fraction stops the later checks.
    fn whole(&mut self, number: f64) -> bool {
        if number.fract() != 0.0 {
            self.issue("Invalid input: expected int, received number");
            return false;
        }
        if number > MAX_SAFE_INTEGER {
            self.issue("Too big: expected int to be <=9007199254740991");
        } else if number < -MAX_SAFE_INTEGER {
            self.issue("Too small: expected int to be >=-9007199254740991");
        }
        true
    }

    /// `z.number().int().min(least).max(most)`.
    pub(super) fn count(&mut self, value: Option<&Value>, least: u32, most: u32) -> Option<Value> {
        let number = self.number(value)?;
        if self.whole(number) {
            self.bounded(number, f64::from(least), f64::from(most));
        }
        Some(Value::Number(number))
    }

    /// `.min(least).max(most)` on a number.
    pub(super) fn bounded(&mut self, number: f64, least: f64, most: f64) {
        if number < least {
            self.issue(format!("Too small: expected number to be >={least}"));
        }
        if number > most {
            self.issue(format!("Too big: expected number to be <={most}"));
        }
    }

    /// `z.number().int().positive()`.
    pub(super) fn generation(&mut self, value: Option<&Value>) -> Option<Value> {
        let number = self.number(value)?;
        if self.whole(number) && number <= 0.0 {
            self.issue("Too small: expected number to be >0");
        }
        Some(Value::Number(number))
    }

    /// `z.enum(options)`: any other value, of any type, is the same issue.
    pub(super) fn choice(&mut self, value: Option<&Value>, options: &[&str]) -> Option<Value> {
        if let Some(Value::String(units)) = value
            && options.iter().any(|option| same(units, option))
        {
            return Some(Value::String(units.clone()));
        }
        let listed: Vec<String> = options
            .iter()
            .map(|option| format!("\"{option}\""))
            .collect();
        self.issue(format!(
            "Invalid option: expected one of {}",
            listed.join("|")
        ));
        None
    }

    /// `z.array(item).max(most)`: every item is checked before the length.
    pub(super) fn list(
        &mut self,
        value: Option<&Value>,
        most: usize,
        item: impl Fn(&mut Self, Option<&Value>) -> Option<Value>,
    ) -> Option<Value> {
        let Some(Value::Array(items)) = value else {
            self.expected("array", value);
            return None;
        };
        let checked: Vec<Option<Value>> = items
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                self.within(&index.to_string(), |checker| item(checker, Some(entry)))
            })
            .collect();
        if items.len() > most {
            self.issue(format!("Too big: expected array to have <={most} items"));
        }
        checked
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .map(Value::Array)
    }

    /// `z.array(item)` with no bound.
    pub(super) fn every(
        &mut self,
        value: Option<&Value>,
        item: impl Fn(&mut Self, Option<&Value>) -> Option<Value>,
    ) -> Option<Value> {
        self.list(value, usize::MAX, item)
    }

    /// `.strict()`: a key the shape does not name. zod never reports `__proto__`.
    pub(super) fn strict(&mut self, object: &Object, shape: &[&str]) {
        let extra: Vec<String> = enumerated(object)
            .into_iter()
            .filter(|key| !same(key, "__proto__") && !shape.iter().any(|known| same(key, known)))
            .map(|key| format!("\"{}\"", String::from_utf16_lossy(key)))
            .collect();
        match extra.as_slice() {
            [] => {}
            [one] => self.issue(format!("Unrecognized key: {one}")),
            many => self.issue(format!("Unrecognized keys: {}", many.join(", "))),
        }
    }

    /// Check `key` of `from` and keep what the check returns under the same key.
    pub(super) fn field(
        &mut self,
        from: &Object,
        to: &mut Object,
        key: &str,
        check: impl FnOnce(&mut Self, Option<&Value>) -> Option<Value>,
    ) {
        if let Some(value) = self.within(key, |checker| check(checker, from.get(key))) {
            to.set(key, value);
        }
    }

    /// `.optional()`: a key that is left out stays out. A null is not left out.
    pub(super) fn optional(
        &mut self,
        from: &Object,
        to: &mut Object,
        key: &str,
        check: impl FnOnce(&mut Self, Option<&Value>) -> Option<Value>,
    ) {
        if from.get(key).is_some() {
            self.field(from, to, key, check);
        }
    }

    /// `.default(value)`: a key that is left out takes the default.
    pub(super) fn defaulted(
        &mut self,
        (from, to): (&Object, &mut Object),
        key: &str,
        default: Value,
        check: impl FnOnce(&mut Self, Option<&Value>) -> Option<Value>,
    ) {
        if from.get(key).is_some() {
            self.field(from, to, key, check);
        } else {
            to.set(key, default);
        }
    }

    /// `z.string()`.
    pub(super) fn any_text(&mut self, value: Option<&Value>) -> Option<Value> {
        self.text(value).map(|units| Value::String(units.to_vec()))
    }

    /// `z.number()`.
    pub(super) fn any_number(&mut self, value: Option<&Value>) -> Option<Value> {
        self.number(value).map(Value::Number)
    }

    /// `z.string().trim().min(least).max(most)`.
    pub(super) fn trimmed(
        &mut self,
        value: Option<&Value>,
        least: usize,
        most: usize,
    ) -> Option<Value> {
        let text = trim(self.text(value)?);
        self.length(text, least, most);
        Some(Value::String(text.to_vec()))
    }

    /// A trimmed string of at most `most` units with no control character or line break.
    pub(super) fn one_line(
        &mut self,
        value: Option<&Value>,
        most: usize,
        refusal: &str,
    ) -> Option<Value> {
        let text = trim(self.text(value)?);
        self.length(text, 1, most);
        if text.iter().copied().any(control) {
            self.issue(refusal);
        }
        Some(Value::String(text.to_vec()))
    }

    /// A string with a pattern and the schema's own message for a mismatch.
    pub(super) fn pattern(
        &mut self,
        value: Option<&Value>,
        most: usize,
        (matches, refusal): (fn(&[u16]) -> bool, &str),
    ) -> Option<Value> {
        let text = self.text(value)?;
        self.length(text, 0, most);
        if !matches(text) {
            self.issue(refusal);
        }
        Some(Value::String(text.to_vec()))
    }

    /// A string of 1 to 4096 units that begins with `/`.
    pub(super) fn absolute(&mut self, value: Option<&Value>, refusal: &str) -> Option<Value> {
        let text = self.text(value)?;
        self.length(text, 1, 4096);
        if text.first() != Some(&u16::from(b'/')) {
            self.issue(refusal);
        }
        Some(Value::String(text.to_vec()))
    }

    /// `CliModeSchema`: 1 to 24 units naming a CLI the registry knows.
    pub(super) fn mode(&mut self, value: Option<&Value>, modes: &Modes) -> Option<Value> {
        let text = self.text(value)?;
        self.length(text, 1, 24);
        match modes.check(text) {
            Mode::Known => {}
            Mode::Unknown => self.issue("Unknown CLI mode"),
            Mode::Unqualified => self.issue(UNQUALIFIED_MODE),
        }
        Some(Value::String(text.to_vec()))
    }
}

pub(super) fn same(units: &[u16], text: &str) -> bool {
    units.iter().copied().eq(text.encode_utf16())
}

/// `\p{Cc}`, U+2028 and U+2029.
pub(super) fn control(unit: u16) -> bool {
    matches!(unit, 0x0000..=0x001f | 0x007f..=0x009f | 0x2028 | 0x2029)
}

/// Own keys as `for (const key in object)` visits them: array indices ascending, then the rest in
/// creation order.
pub(super) fn enumerated(object: &Object) -> Vec<&[u16]> {
    let mut indexed: Vec<(u32, &[u16])> = Vec::new();
    let mut named: Vec<&[u16]> = Vec::new();
    for (key, _) in object.entries() {
        match array_index(key) {
            Some(index) => indexed.push((index, key)),
            None => named.push(key),
        }
    }
    indexed.sort_unstable_by_key(|(index, _)| *index);
    indexed
        .into_iter()
        .map(|(_, key)| key)
        .chain(named)
        .collect()
}
