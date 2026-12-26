//! Screen patterns from the CLI registry, restricted to what JavaScript and the Rust `regex`
//! crate read the same way (owner decision D4, 2026-12-19).
//!
//! `clis.json` patterns were JavaScript regular expressions. The Rust owner of work detection
//! compiles them with `regex`, which has no look-around or back-references, and whose `\d`,
//! `\w`, `\s`, `\b` and `.` are Unicode-aware where JavaScript's are not. A pattern is
//! therefore accepted only when it is written in the common subset, and its class escapes are
//! rewritten to the exact JavaScript sets before it is compiled, so one source means the same
//! thing on both sides while the TypeScript detectors still run beside this one. Anything
//! outside the subset is refused at load time with the construct and its offset, never
//! approximated.
use crate::screen_text::JS_SPACE_CLASS;
use regex::Regex;
use std::fmt;

mod translate;

/// Longest pattern a user may configure, in UTF-16 units: `compileVersionRegex`'s cap.
pub const MAX_SOURCE_UNITS: usize = 200;

/// Why a pattern is not compiled.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// Longer than [`MAX_SOURCE_UNITS`].
    TooLong(usize),
    /// A quantified group holding a quantifier, the shape the TypeScript guard refuses.
    NestedQuantifier,
    /// A construct outside the common subset, at this byte offset of the source.
    Unsupported { construct: String, at: usize },
    /// The translated pattern did not compile.
    Invalid(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong(units) => write!(
                f,
                "is {units} characters long; at most {MAX_SOURCE_UNITS} are accepted"
            ),
            Self::NestedQuantifier => f.write_str(
                "nests a quantifier inside a quantified group, which is refused as a backtracking risk",
            ),
            Self::Unsupported { construct, at } => write!(
                f,
                "uses {construct} at offset {at}, which the Rust regex subset does not read the same way \
                 (no look-around, back-references, named groups, inline flags or Unicode escapes)"
            ),
            Self::Invalid(error) => write!(f, "does not compile: {error}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// A compiled registry pattern together with the source it was written as.
#[derive(Clone, Debug)]
pub struct ScreenRegex {
    source: String,
    regex: Regex,
}

impl ScreenRegex {
    /// Compile a pattern a user may have written: the TypeScript guard's length and nesting
    /// limits apply, then the common-subset rules.
    pub fn user(source: &str) -> Result<Self, Refusal> {
        let units = source.encode_utf16().count();
        if units > MAX_SOURCE_UNITS {
            return Err(Refusal::TooLong(units));
        }
        if nested_quantifier(source) {
            return Err(Refusal::NestedQuantifier);
        }
        Self::shipped(source)
    }

    /// Compile a pattern this build ships. The length and nesting guards protect a
    /// backtracking engine from configuration; they do not bind patterns written here.
    pub fn shipped(source: &str) -> Result<Self, Refusal> {
        let translated = translate::translate(source)?;
        let regex = Regex::new(&translated).map_err(|error| Refusal::Invalid(error.to_string()))?;
        Ok(Self {
            source: source.to_owned(),
            regex,
        })
    }

    /// The pattern as configured.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// How many capture groups the pattern declares.
    pub fn groups(&self) -> usize {
        self.regex.captures_len() - 1
    }

    /// `RegExp.prototype.test`.
    pub fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text)
    }

    /// `text.replace(pattern_with_g_flag, with)`, taking `with` literally.
    pub fn replace_all(&self, text: &str, with: &str) -> String {
        self.regex
            .replace_all(text, regex::NoExpand(with))
            .into_owned()
    }

    /// `match[1] ?? match[0]` of the leftmost match; `None` when nothing matched.
    pub fn group_or_whole<'t>(&self, text: &'t str) -> Option<&'t str> {
        let captures = self.regex.captures(text)?;
        captures
            .get(1)
            .or_else(|| captures.get(0))
            .map(|found| found.as_str())
    }

    /// The leftmost match starting at or after byte `start`: where it starts, and the first
    /// capture group that took part in it. A shipped rewrite that splits one JavaScript group
    /// over alternatives answers through whichever alternative matched.
    pub fn first_group_at<'t>(&self, text: &'t str, start: usize) -> Option<FirstGroup<'t>> {
        let captures = self.regex.captures_at(text, start)?;
        let start = captures.get(0)?.start();
        let group = captures
            .iter()
            .skip(1)
            .flatten()
            .next()
            .map(|group| group.as_str());
        Some(FirstGroup { start, group })
    }
}

/// See [`ScreenRegex::first_group_at`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FirstGroup<'t> {
    pub start: usize,
    pub group: Option<&'t str>,
}

/// `compileVersionRegex`'s nested-quantifier test, `/\([^)]*[+*][^)]*\)\s*[+*{]/`.
fn nested_quantifier(source: &str) -> bool {
    static NESTED: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        crate::screen_text::built(&format!(r"\([^)]*[+*][^)]*\)[{JS_SPACE_CLASS}]*[+*{{]"))
    });
    NESTED.is_match(source)
}

#[cfg(test)]
mod tests;
