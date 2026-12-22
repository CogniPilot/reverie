//! Read one registry entry's screen fields, with the TypeScript schema's bounds.
use super::{
    CliScreenPatterns, Field, ModelRule, PatternError, Problem, WatchingRule, conversions,
};
use crate::screen_regex::{Refusal, ScreenRegex};
use serde_json::Value;

/// The most rows a watching or model window may span (`watchingLines`, `screenLines`).
pub(super) const MAX_WINDOW_ROWS: u64 = 8;
const UNMERGEABLE: [&str; 3] = ["__proto__", "constructor", "prototype"];

/// Where an entry's values came from, which decides how strictly a pattern is read.
#[derive(Clone, Copy)]
pub(super) enum Origin<'a> {
    /// The shipped registry itself.
    Shipped,
    /// A `clis.json` override merged over this shipped entry: a field it left alone is
    /// read as shipped, a field it changed as a user pattern.
    Override(&'a Value),
    /// A custom entry: uses the common subset and the exact shipped conversions.
    Custom,
}

pub(super) fn id(value: &Value) -> Option<&str> {
    value.get("id").and_then(Value::as_str)
}

/// `registry.ts` `deepMerge`: objects merge key-wise, anything else replaces, null keeps.
pub(super) fn merge(base: &Value, change: &Value) -> Value {
    match (base, change) {
        (_, Value::Null) => base.clone(),
        (Value::Object(base), Value::Object(change)) => {
            let mut merged = base.clone();
            for (key, value) in change {
                if UNMERGEABLE.contains(&key.as_str()) {
                    continue;
                }
                let next = merged
                    .get(key)
                    .map_or_else(|| value.clone(), |old| merge(old, value));
                merged.insert(key.clone(), next);
            }
            Value::Object(merged)
        }
        _ => change.clone(),
    }
}

fn lookup<'v>(value: &'v Value, path: &str) -> Option<&'v Value> {
    path.split('.')
        .try_fold(value, |node, key| node.get(key))
        .filter(|found| !found.is_null())
}

struct Reader<'a> {
    id: String,
    value: &'a Value,
    origin: Origin<'a>,
}

struct Compiled {
    line: ScreenRegex,
    refuse: Option<String>,
    known_capture: bool,
}

pub(super) fn compile(
    value: &Value,
    origin: Origin<'_>,
) -> Result<CliScreenPatterns, PatternError> {
    let reader = Reader {
        id: id(value).unwrap_or("(unnamed)").to_owned(),
        value,
        origin,
    };
    reader.work_detect_complete()?;
    Ok(CliScreenPatterns {
        prompt_glyph: reader.text("capabilities.workDetect.promptGlyph", 8)?,
        working_line: reader
            .pattern(Field::WorkingLine)?
            .map(|compiled| compiled.line),
        watching: reader.watching()?,
        awaiting_line: reader
            .pattern(Field::AwaitingLine)?
            .map(|compiled| compiled.line),
        composer_ready_mark: reader.text("capabilities.composerReadyMark", 64)?,
        model: reader.model()?,
        version_regex: reader
            .pattern(Field::VersionRegex)?
            .map(|compiled| compiled.line),
        identity_regex: reader
            .pattern(Field::IdentityRegex)?
            .map(|compiled| compiled.line),
        id: reader.id,
    })
}

impl Reader<'_> {
    fn error(&self, field: &str, problem: Problem) -> PatternError {
        PatternError {
            entry: self.id.clone(),
            field: field.to_owned(),
            problem,
        }
    }

    fn shape(&self, field: &str, problem: &str) -> PatternError {
        self.error(field, Problem::Shape(problem.to_owned()))
    }

    fn present(&self, path: &str) -> bool {
        lookup(self.value, path).is_some()
    }

    /// A required pair of `workDetect`, as its schema object requires them.
    fn work_detect_complete(&self) -> Result<(), PatternError> {
        if !self.present("capabilities.workDetect") {
            return Ok(());
        }
        for field in ["promptGlyph", "workingLine"] {
            let path = format!("capabilities.workDetect.{field}");
            if !self.present(&path) {
                return Err(self.shape(&path, "is required when workDetect is declared"));
            }
        }
        Ok(())
    }

    fn text(&self, path: &str, max_units: usize) -> Result<Option<String>, PatternError> {
        let Some(found) = lookup(self.value, path) else {
            return Ok(None);
        };
        let units = found.as_str().map_or(0, |text| text.encode_utf16().count());
        match found.as_str() {
            Some(text) if (1..=max_units).contains(&units) => Ok(Some(text.to_owned())),
            _ => Err(self.shape(
                path,
                &format!("must be a string of 1 to {max_units} characters"),
            )),
        }
    }

    fn rows(&self, path: &str, default: usize) -> Result<usize, PatternError> {
        let Some(found) = lookup(self.value, path) else {
            return Ok(default);
        };
        match found.as_u64() {
            Some(rows @ 1..=MAX_WINDOW_ROWS) => Ok(usize::try_from(rows).unwrap_or(default)),
            _ => Err(self.shape(path, "must be a whole number from 1 to 8")),
        }
    }

    fn shipped(&self, path: &str, source: &str) -> bool {
        match self.origin {
            Origin::Shipped => true,
            Origin::Override(base) => lookup(base, path).and_then(Value::as_str) == Some(source),
            Origin::Custom => false,
        }
    }

    fn pattern(&self, field: Field) -> Result<Option<Compiled>, PatternError> {
        let path = field.path();
        let Some(found) = lookup(self.value, path) else {
            return Ok(None);
        };
        let Some(source) = found.as_str().filter(|source| !source.is_empty()) else {
            return Err(self.shape(path, "must be a non-empty string"));
        };
        if let Some(conversion) = conversions::find(field, source) {
            let line = ScreenRegex::shipped(conversion.rust)
                .map_err(|refusal| self.error(path, Problem::Refused(refusal)))?;
            let refuse = conversion.refuse.map(str::to_owned);
            return Ok(Some(Compiled {
                line,
                refuse,
                known_capture: true,
            }));
        }
        if !self.shipped(path, source) {
            let line = ScreenRegex::user(source)
                .map_err(|refusal| self.error(path, Problem::Refused(refusal)))?;
            return Ok(Some(Compiled {
                line,
                refuse: None,
                known_capture: false,
            }));
        }
        let line = ScreenRegex::shipped(source).map_err(|refusal| match refusal {
            Refusal::Unsupported { .. } => self.error(path, Problem::Unconverted),
            refusal => self.error(path, Problem::Refused(refusal)),
        })?;
        Ok(Some(Compiled {
            line,
            refuse: None,
            known_capture: true,
        }))
    }

    fn watching(&self) -> Result<Option<WatchingRule>, PatternError> {
        let rows_path = "capabilities.workDetect.watchingLines";
        let Some(compiled) = self.pattern(Field::WatchingLine)? else {
            if self.present(rows_path) {
                return Err(self.shape(rows_path, "has nothing to bound without a watchingLine"));
            }
            return Ok(None);
        };
        Ok(Some(WatchingRule {
            line: compiled.line,
            rows: self.rows(rows_path, crate::activity::WATCHING_TAIL_LINES)?,
            refuse_row: compiled.refuse,
        }))
    }

    fn model(&self) -> Result<Option<ModelRule>, PatternError> {
        let path = Field::ScreenLine.path();
        let detect = "capabilities.modelDetect";
        let Some(compiled) = self.pattern(Field::ScreenLine)? else {
            return self.model_without_line(detect).map(|()| None);
        };
        if !compiled.known_capture && compiled.line.groups() != 1 {
            return Err(self.shape(path, "must declare exactly one capture group (the model)"));
        }
        Ok(Some(ModelRule {
            line: compiled.line,
            rows: self.rows("capabilities.modelDetect.screenLines", 1)?,
            reject_words: self.reject_words()?,
            refuse_prefix: compiled.refuse,
        }))
    }

    fn model_without_line(&self, detect: &str) -> Result<(), PatternError> {
        if !self.present(detect) {
            return Ok(());
        }
        for field in ["screenLines", "rejectWords"] {
            let path = format!("{detect}.{field}");
            if self.present(&path) {
                return Err(self.shape(&path, "has nothing to work on without a screenLine"));
            }
        }
        if !self.present(&format!("{detect}.configResolver")) {
            return Err(self.shape(detect, "declares nothing to read"));
        }
        Ok(())
    }

    fn reject_words(&self) -> Result<Vec<String>, PatternError> {
        let path = "capabilities.modelDetect.rejectWords";
        let Some(found) = lookup(self.value, path) else {
            return Ok(Vec::new());
        };
        let words = found
            .as_array()
            .filter(|words| words.len() <= 32)
            .and_then(|words| {
                words
                    .iter()
                    .map(|word| {
                        word.as_str()
                            .filter(|word| single_token(word))
                            .map(str::to_owned)
                    })
                    .collect::<Option<Vec<_>>>()
            });
        words.ok_or_else(|| {
            self.shape(
                path,
                "must be at most 32 single words of 1 to 40 characters",
            )
        })
    }
}

fn single_token(word: &str) -> bool {
    let units = word.encode_utf16().count();
    (1..=40).contains(&units) && !word.chars().any(reverie_core::terminal_composer::js_space)
}
