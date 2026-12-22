//! The screen patterns of every CLI the Office runs: the shipped ones and the overrides and
//! custom entries of `~/.reverie/clis.json` (owner decision D4).
//!
//! The shipped values are generated from the TypeScript registry (`config/cli-registry/
//! stock.ts`) into `registry/stock-patterns.json` by `apps/web/test/pane-activity-parity.test.ts`,
//! which fails while the file is stale, so the registry stays the one place they are written.
//! Three shipped patterns use look-around; [`conversions`] holds their Rust-subset rewrites,
//! keyed by the exact TypeScript source, so a changed registry pattern without a matching
//! rewrite fails the stock load (and its test) instead of drifting.
//!
//! A user pattern must be in the common subset ([`crate::screen_regex`]). One that is not is
//! refused at load with the entry and field named: an override of a shipped CLI falls back
//! to the shipped definition and a custom entry is dropped, as the TypeScript loader does
//! for an entry that fails validation.
use crate::screen_regex::{Refusal, ScreenRegex};
use serde_json::{Map, Value};
use std::{fmt, sync::LazyLock};

mod conversions;
mod entry;
#[cfg(test)]
mod tests;

pub use conversions::{CONVERSIONS, Conversion};

/// The registry generated from the TypeScript stock catalog.
pub const STOCK_JSON: &str = include_str!("../registry/stock-patterns.json");

/// Where a CLI draws its background-work chip, and what row it never counts.
#[derive(Clone, Debug)]
pub struct WatchingRule {
    pub line: ScreenRegex,
    /// How many non-blank rows from the bottom are searched.
    pub rows: usize,
    /// A row containing this text is refused whole (Claude's Artifact comment monitor).
    pub refuse_row: Option<String>,
}

/// Where a CLI's own chrome names its model.
#[derive(Clone, Debug)]
pub struct ModelRule {
    pub line: ScreenRegex,
    /// How many non-blank rows from the bottom are joined for the search, at most 8.
    pub rows: usize,
    /// Fields that are never the model, compared case-insensitively.
    pub reject_words: Vec<String>,
    /// A field starting with this is a placeholder, read as no model (opencode's
    /// `No provider `); the search goes on from the next start position.
    pub refuse_prefix: Option<String>,
}

/// Everything the pane readers need to know about one CLI.
#[derive(Clone, Debug, Default)]
pub struct CliScreenPatterns {
    pub id: String,
    /// Its composer glyph (`capabilities.workDetect.promptGlyph`).
    pub prompt_glyph: Option<String>,
    pub working_line: Option<ScreenRegex>,
    pub watching: Option<WatchingRule>,
    pub awaiting_line: Option<ScreenRegex>,
    /// Literal text that shows its composer (`capabilities.composerReadyMark`).
    pub composer_ready_mark: Option<String>,
    pub model: Option<ModelRule>,
    pub version_regex: Option<ScreenRegex>,
    pub identity_regex: Option<ScreenRegex>,
}

/// The pattern fields of a registry entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    WorkingLine,
    WatchingLine,
    AwaitingLine,
    ScreenLine,
    VersionRegex,
    IdentityRegex,
}

impl Field {
    pub fn path(self) -> &'static str {
        match self {
            Self::WorkingLine => "capabilities.workDetect.workingLine",
            Self::WatchingLine => "capabilities.workDetect.watchingLine",
            Self::AwaitingLine => "capabilities.workDetect.awaitingLine",
            Self::ScreenLine => "capabilities.modelDetect.screenLine",
            Self::VersionRegex => "discovery.version.regex",
            Self::IdentityRegex => "discovery.identity.regex",
        }
    }
}

/// Why one entry's patterns were not loaded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PatternError {
    pub entry: String,
    /// The field path, e.g. `capabilities.workDetect.watchingLine`.
    pub field: String,
    pub problem: Problem,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Problem {
    Refused(Refusal),
    /// A field of the wrong type or out of bounds.
    Shape(String),
    /// A shipped look-around pattern with no Rust rewrite for its current source.
    Unconverted,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { entry, field, .. } = self;
        match &self.problem {
            Problem::Refused(refusal) => write!(f, "CLI \"{entry}\": {field} {refusal}"),
            Problem::Shape(problem) => write!(f, "CLI \"{entry}\": {field} {problem}"),
            Problem::Unconverted => write!(
                f,
                "CLI \"{entry}\": the shipped {field} has no Rust-subset rewrite for its current source"
            ),
        }
    }
}

impl std::error::Error for PatternError {}

/// The effective registry: stock entries in their shipped order, then custom ones.
#[derive(Debug, Default)]
pub struct Resolved {
    pub entries: Vec<CliScreenPatterns>,
    /// One line per refused override or dropped custom entry, naming it.
    pub warnings: Vec<String>,
}

impl Resolved {
    pub fn get(&self, id: &str) -> Option<&CliScreenPatterns> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

/// The shipped entries as JSON objects, in order.
fn stock_values() -> Result<Vec<Value>, PatternError> {
    let shape = |problem: String| PatternError {
        entry: "(stock)".to_owned(),
        field: "clis".to_owned(),
        problem: Problem::Shape(problem),
    };
    let file: Value = serde_json::from_str(STOCK_JSON).map_err(|error| shape(error.to_string()))?;
    match file.get("clis") {
        Some(Value::Array(entries)) => Ok(entries.clone()),
        _ => Err(shape("is not a list".to_owned())),
    }
}

/// Compile every shipped entry. Fails only on a build whose data and rewrites disagree,
/// which the crate's tests refuse.
pub fn load_stock() -> Result<Vec<CliScreenPatterns>, PatternError> {
    stock_values()?
        .iter()
        .map(|value| entry::compile(value, entry::Origin::Shipped))
        .collect()
}

/// Compile a registry entry already merged and checked by the Office registry.
pub fn compile_effective(value: &Value) -> Result<CliScreenPatterns, PatternError> {
    static STOCK: LazyLock<Result<Vec<Value>, PatternError>> = LazyLock::new(stock_values);
    let stock = STOCK.as_ref().map_err(Clone::clone)?;
    let origin = stock
        .iter()
        .find(|base| entry::id(base) == entry::id(value))
        .map_or(entry::Origin::Custom, entry::Origin::Override);
    entry::compile(value, origin)
}

/// Merge a `clis.json` document over the shipped entries, as the TypeScript loader does.
pub fn resolve(file: &str) -> Result<Resolved, PatternError> {
    let stock = stock_values()?;
    let overrides = match serde_json::from_str::<Value>(file) {
        Ok(Value::Object(mut document)) => match document.remove("clis") {
            Some(Value::Object(clis)) => clis,
            _ => return fallback(&stock, "the file has no \"clis\" object"),
        },
        Ok(_) => return fallback(&stock, "the file is not a JSON object"),
        Err(error) => return fallback(&stock, &format!("the file is not valid JSON ({error})")),
    };
    resolve_overrides(&stock, &overrides)
}

fn fallback(stock: &[Value], why: &str) -> Result<Resolved, PatternError> {
    let mut resolved = resolve_overrides(stock, &Map::new())?;
    resolved.warnings.push(format!(
        "clis.json was ignored: {why}; using the shipped CLIs."
    ));
    Ok(resolved)
}

fn resolve_overrides(
    stock: &[Value],
    overrides: &Map<String, Value>,
) -> Result<Resolved, PatternError> {
    let mut resolved = Resolved::default();
    for shipped in stock {
        let id = entry::id(shipped).unwrap_or_default();
        let base = entry::compile(shipped, entry::Origin::Shipped)?;
        let Some(change) = overrides.get(id) else {
            resolved.entries.push(base);
            continue;
        };
        match entry::compile(
            &entry::merge(shipped, change),
            entry::Origin::Override(shipped),
        ) {
            Ok(merged) => resolved.entries.push(merged),
            Err(error) => {
                resolved
                    .warnings
                    .push(format!("{error}; using the shipped definition."));
                resolved.entries.push(base);
            }
        }
    }
    for (id, custom) in overrides {
        if resolved.get(id).is_some() {
            continue;
        }
        let mut custom = custom.clone();
        if let Value::Object(fields) = &mut custom {
            fields.insert("id".to_owned(), Value::String(id.clone()));
        }
        match entry::compile(&custom, entry::Origin::Custom) {
            Ok(patterns) => resolved.entries.push(patterns),
            Err(error) => resolved
                .warnings
                .push(format!("{error}; the entry was dropped.")),
        }
    }
    Ok(resolved)
}
