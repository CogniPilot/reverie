//! The Employee Journal's browser-era turn directives, with the same whitespace and word boundaries.
use regex_lite::{Regex, RegexBuilder};
use std::sync::LazyLock;

const SPACE: &str = r"[\x09-\x0d \u{00a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";
const DASH: &str = r"(?:\s|[-‐-―])+";

static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    compile(concat!(
        r"\b(?:this|the)\s+(?:turn|message|request|reply|session|task|one)\s+",
        r"(?:is|stays|remains|must\s+be|should\s+be)\s+read{dash}only\b",
        r"|(?:^|[.!?\n]\s*)read{dash}only\s*(?:[:,.!]|$)",
    ))
});

static DESCRIPTIVE: LazyLock<Regex> = LazyLock::new(|| {
    compile(concat!(
        r"\bread{dash}only\s+(?:diagnos[ie]s|inventory|inventories|reviews?|checks?|",
        r"audits?|analys[ie]s|investigations?|inspections?|data\s+points?|scope|access|",
        r"sources?|gates?|copy|view|probes?|pass|reports?|look|from\s+(?:the\s+)?(?:source|code))\b",
    ))
});

static PROHIBITION: LazyLock<Regex> = LazyLock::new(|| {
    compile(concat!(
        r"\bread{dash}only\b|\b(?:do\s+not|don't|don’t|never)\s+(?:write|commit)\b",
        r"|\b(?:do\s+not|don't|don’t|never)\s+(?:create|save)\s+(?:a\s+)?journal\b",
    ))
});

static REMEMBER: LazyLock<Regex> = LazyLock::new(|| {
    compile(concat!(
        r"\bremember\s+(?:this|that|it|to)\b|",
        r"\b(?:save|note|journal|log)\s+(?:this|that|it)\b|",
        r"\bwrite\s+(?:this|that|it)\s+down\b|",
        r"\b(?:don't|don’t|do\s+not)\s+forget\b|",
        r"\bkeep\s+(?:this|that|it)\s+in\s+mind\b|",
        r"\b(?:add|put)\s+(?:this|that|it)\s+(?:to|in)\s+(?:your\s+)?journal\b",
    ))
});

fn compile(template: &str) -> Regex {
    let pattern = template.replace("{dash}", DASH).replace(r"\s", SPACE);
    RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .build()
        .expect("constant Office journal directive pattern")
}

#[derive(Clone, Copy)]
pub struct Intent {
    pub read_only: bool,
    pub asks_to_remember: bool,
}

#[derive(Clone, Copy)]
pub enum Gate {
    TurnUnavailable,
    AuthoredByCaller,
    ReadOnly,
    NeedsReason,
    Allowed,
}

impl Gate {
    pub fn name(self) -> &'static str {
        match self {
            Self::TurnUnavailable => "turnUnavailable",
            Self::AuthoredByCaller => "authoredByCaller",
            Self::ReadOnly => "readOnly",
            Self::NeedsReason => "needsReason",
            Self::Allowed => "allowed",
        }
    }
}

/// An explicit no-write directive vetoes a save. A request to remember can only satisfy the reason gate.
pub fn inspect(text: &[u16]) -> Intent {
    let mut plain = String::from_utf16_lossy(text);
    let asks_to_remember = REMEMBER.is_match(&plain);
    plain.retain(|character| !matches!(character, '*' | '_' | '`' | '~'));
    let read_only =
        DIRECTIVE.is_match(&plain) || PROHIBITION.is_match(&DESCRIPTIVE.replace_all(&plain, ""));
    Intent {
        read_only,
        asks_to_remember,
    }
}

pub fn evaluate(text: Option<&[u16]>, from_self: bool, has_reason: bool) -> (Gate, Option<Intent>) {
    let Some(text) = text else {
        return (Gate::TurnUnavailable, None);
    };
    let intent = inspect(text);
    let gate = if from_self {
        Gate::AuthoredByCaller
    } else if intent.read_only {
        Gate::ReadOnly
    } else if !has_reason && !intent.asks_to_remember {
        Gate::NeedsReason
    } else {
        Gate::Allowed
    };
    (gate, Some(intent))
}

#[cfg(test)]
mod tests {
    use super::{Gate, evaluate};

    #[test]
    fn explicit_veto_precedes_the_reason_and_js_spaces_keep_their_meaning() {
        for (text, gate) in [
            (
                "Remember this. This task is **read–only** from source",
                "readOnly",
            ),
            ("Don't commit; remember this", "readOnly"),
            ("Remember\u{feff}this after a read-only review", "allowed"),
            ("Do you remember the review?", "needsReason"),
            ("Save\u{0085}this", "needsReason"),
            ("read only:\u{00a0}report the result", "readOnly"),
        ] {
            assert_eq!(
                evaluate(Some(&text.encode_utf16().collect::<Vec<_>>()), false, false)
                    .0
                    .name(),
                gate
            );
        }
        assert!(matches!(
            evaluate(None, false, true).0,
            Gate::TurnUnavailable
        ));
        assert!(matches!(
            evaluate(Some(&[b'a'.into()]), true, true).0,
            Gate::AuthoredByCaller
        ));
    }
}
