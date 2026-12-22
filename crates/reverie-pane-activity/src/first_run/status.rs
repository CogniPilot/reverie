//! Say where a session short of its composer is parked, and how the Office knows.
use super::{
    ReportReason, ScreenAnswer, ScreenReadOptions, ScreenReading, name_provider_screen,
    shows_composer_row,
};
use crate::{
    first_run::FirstRunScanEnd,
    screen_regex::ScreenRegex,
    screen_text::{compact_screen_text, plain_screen, take_units, trim, units},
};
use reverie_core::terminal_composer::admission::{LimitSurface, limit_surface};
use std::sync::LazyLock;

/// The supported way out of either cross-account screen under an explicit `ask`.
pub const CROSS_ACCOUNT_OWNER_ACTION: &str = "The office answers this by itself unless the company settings say \"ask\" for this employee. To let it copy the conversation to the new account and continue, remove that answer or set it to \"copy\" (PUT /api/company/settings, {\"crossAccountResumeByEmployee\": {\"<employee id>\": \"copy\"}}), or choose in the employee's terminal. Exit and Go Back are never chosen.";

const SHAPE_ROWS: usize = 16;
const SHAPE_ROW_LENGTH: usize = 100;

/// What kind of screen holds the session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenKind {
    /// One the Office answers.
    FirstRun,
    /// A sign-in, never typed into.
    Credential,
    /// A choice that is the owner's, never typed into.
    Decision,
}

impl ScreenKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::FirstRun => "first-run",
            Self::Credential => "credential",
            Self::Decision => "decision",
        }
    }
}

/// How the Office knows the screen is what the pane shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenProof {
    /// This frame shows the screen's own widget.
    Widget,
    /// A pane this Office launched that has not shown its composer since, nor does now.
    Launch,
    /// Only its words, which a conversation quoting it shows as well.
    Words,
}

impl ScreenProof {
    pub fn code(self) -> &'static str {
        match self {
            Self::Widget => "widget",
            Self::Launch => "launch",
            Self::Words => "words",
        }
    }
}

/// Why a session has not reached its composer.
#[derive(Clone, Debug, PartialEq)]
pub struct StartupScreenStatus {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: ScreenKind,
    /// The Office is still working through it.
    pub answering: bool,
    pub shown: ScreenProof,
    /// The usage-limit menu only: when its stated limit resets, epoch ms.
    pub reset_at: Option<f64>,
}

const UNKNOWN: StartupScreenStatus = StartupScreenStatus {
    id: "unknown-startup-screen",
    label: "a start-up screen the office does not know",
    kind: ScreenKind::FirstRun,
    answering: false,
    shown: ScreenProof::Launch,
    reset_at: None,
};

const USAGE_LIMIT_MENU: StartupScreenStatus = StartupScreenStatus {
    id: "usage-limit-menu",
    label: "the provider's usage-limit menu",
    kind: ScreenKind::FirstRun,
    answering: false,
    shown: ScreenProof::Launch,
    reset_at: None,
};

pub fn startup_screen_status(
    reading: &ScreenReading,
    answering: bool,
    short_of_composer: bool,
) -> StartupScreenStatus {
    let kind = match reading.answer {
        ScreenAnswer::Report {
            reason: ReportReason::Credential,
            ..
        } => ScreenKind::Credential,
        ScreenAnswer::Report {
            reason: ReportReason::Decision,
            ..
        } => ScreenKind::Decision,
        _ => ScreenKind::FirstRun,
    };
    let shown = match (reading.live, short_of_composer) {
        (true, _) => ScreenProof::Widget,
        (false, true) => ScreenProof::Launch,
        (false, false) => ScreenProof::Words,
    };
    StartupScreenStatus {
        id: reading.screen.id,
        label: reading.screen.label,
        kind,
        answering: kind == ScreenKind::FirstRun && answering,
        shown,
        reset_at: None,
    }
}

/// What a session's own scan says about its launch.
pub trait StartupScanView {
    fn active(&self) -> bool;
    fn end_reason(&self) -> Option<FirstRunScanEnd>;
    /// Launched by this Office and not seen at its composer since.
    fn short_of_composer(&self) -> bool;
    fn answering(&self, screen_id: &str, now: u64) -> bool;
}

/// A screen no row names, read as the usage-limit menu where it is that menu.
fn unnamed_startup_screen(text: &str, now: f64) -> StartupScreenStatus {
    if limit_surface(text) != Some(LimitSurface::Menu) {
        return UNKNOWN;
    }
    let plain: Vec<u16> = crate::screen_text::strip_ansi(text)
        .encode_utf16()
        .collect();
    let reset_at = reverie_contracts::provider_usage::reset(&plain, now)
        .map(|reset| reset.at as f64)
        .filter(|&at| at > now);
    StartupScreenStatus {
        reset_at,
        ..USAGE_LIMIT_MENU
    }
}

/// The start-up screen a pane is parked on, with how the Office knows. A screen the table
/// does not name is reported only on positive evidence the pane never left its start-up.
pub fn read_startup_screen(
    text: &str,
    scan: &dyn StartupScanView,
    now: u64,
    options: &ScreenReadOptions<'_>,
) -> Option<StartupScreenStatus> {
    let reading = name_provider_screen(text, options);
    let short = scan.short_of_composer() && !shows_composer_row(text, options.composer_glyph);
    if let Some(reading) = reading {
        return Some(startup_screen_status(
            &reading,
            scan.answering(reading.screen.id, now),
            short,
        ));
    }
    if !short || scan.active() || scan.end_reason().is_none() {
        return None;
    }
    let compact = compact_screen_text(text);
    let mark = options
        .composer_mark
        .map(compact_screen_text)
        .unwrap_or_default();
    if units(&mark) < 3
        || options.composer_glyph.is_none_or(str::is_empty)
        || compact.is_empty()
        || compact.contains(&mark)
    {
        return None;
    }
    Some(unnamed_startup_screen(text, now as f64))
}

fn shape_pattern(source: &str) -> ScreenRegex {
    ScreenRegex::shipped(source)
        .unwrap_or_else(|refusal| panic!("screen shape pattern {source}: {refusal}"))
}

/// Replacements that keep links, addresses, paths, keys and tokens out of a logged shape.
static REDACTIONS: LazyLock<[(ScreenRegex, &str); 5]> = LazyLock::new(|| {
    [
        (shape_pattern(r"[A-Za-z][A-Za-z0-9+.-]*:\/\/\S+"), "<link>"),
        (shape_pattern(r"\S+@\S+\.\S+"), "<address>"),
        (
            shape_pattern(r"(?:~|\.{1,2})?\/[^\s/]+(?:\/[^\s/]*)+"),
            "<path>",
        ),
        (shape_pattern(r"\b[sS][kK]-[\w.*…-]+"), "<key>"),
        (
            shape_pattern(r"[\w+/=.-]*\d[\w+/=.-]{11,}|[\w+/=-]{24,}"),
            "<token>",
        ),
    ]
});

/// The shape of a screen for the log: its last rows, shortened, with anything that could be
/// a secret or a private detail replaced.
pub fn screen_shape(text: &str) -> String {
    static CONTROLS: LazyLock<regex::Regex> =
        LazyLock::new(|| crate::screen_text::built(r"[\x00-\x1f\x7f-\x9f]+"));
    let plain = plain_screen(text);
    let rows: Vec<String> = plain
        .split('\n')
        .map(|row| trim(&CONTROLS.replace_all(row, " ")).to_owned())
        .filter(|row| !row.is_empty())
        .collect();
    let rows = &rows[rows.len().saturating_sub(SHAPE_ROWS)..];
    rows.iter()
        .map(|row| take_units(&redact(row), SHAPE_ROW_LENGTH).to_owned())
        .collect::<Vec<_>>()
        .join(" | ")
}

fn redact(row: &str) -> String {
    REDACTIONS
        .iter()
        .fold(row.to_owned(), |row, (pattern, replacement)| {
            pattern.replace_all(&row, replacement)
        })
}

/// One plain sentence for a session parked on a start-up screen.
pub fn describe_startup_screen(who: &str, status: &StartupScreenStatus) -> String {
    let label = status.label;
    match (status.kind, status.answering) {
        (ScreenKind::Credential, _) => format!(
            "{who} is waiting at {label}. The office never answers a sign-in prompt: that plan has to be signed in before this session can start."
        ),
        (ScreenKind::Decision, _) => format!(
            "{who} is waiting at {label}. That choice is the owner's, so the office has not answered it. {CROSS_ACCOUNT_OWNER_ACTION}"
        ),
        (ScreenKind::FirstRun, true) => {
            format!(
                "{who} has not reached its composer yet: the office is still answering {label}."
            )
        }
        (ScreenKind::FirstRun, false) => {
            format!("{who} is stuck at {label}, which the office could not answer on its own.")
        }
    }
}
