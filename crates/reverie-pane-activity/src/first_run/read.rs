//! Match a frame against the table.
use super::{
    Choose, Liveness, PROVIDER_SCREENS, ProviderScreen, SELECTION_MARK, ScreenAnswer, ScreenKey,
    ScreenReadOptions, ScreenReading, standing_answer,
};
use crate::screen_text::{built, compact_screen_text, plain_screen, trim, units};
use regex::Regex;
use std::sync::LazyLock;

/// What may stand between the mark and an option's text: a `1.` or a check mark.
static OPTION_PREFIX: LazyLock<Regex> = LazyLock::new(|| built(r"^(?:[0-9]+\.|[✔✓])+"));
/// What may follow a continue prompt at the end of the screen: its own ellipsis.
static CONTINUE_TAIL: LazyLock<Regex> = LazyLock::new(|| built(r"^[.…]{0,3}$"));
/// A row that begins with a rule: the line Claude draws above and below its composer.
static RULE_ROW: LazyLock<Regex> = LazyLock::new(|| built(r"^[─━═]{8}"));

fn last_index_of_any(compact: &str, phrases: &[&str]) -> Option<usize> {
    phrases
        .iter()
        .filter_map(|phrase| compact.rfind(phrase))
        .max()
}

/// Where a row's markers put it, or `None` when either group is missing.
fn marker_position(compact: &str, screen: &ProviderScreen) -> Option<usize> {
    let first = last_index_of_any(compact, screen.markers[0])?;
    let second = last_index_of_any(compact, screen.markers[1])?;
    Some(first.min(second))
}

/// The words of a row are present; not that its widget is live.
pub fn has_screen_markers(text: &str, screen: &ProviderScreen) -> bool {
    marker_position(&compact_screen_text(text), screen).is_some()
}

/// The text after the last mark with its option prefix removed, and where the mark sits.
fn selected<'c>(compact: &'c str, mark: &str) -> Option<(&'c str, usize)> {
    let at = compact.rfind(mark)?;
    let after = &compact[at + mark.len()..];
    let prefix = OPTION_PREFIX.find(after).map_or(0, |found| found.end());
    Some((&after[prefix..], at))
}

fn on_any(selected: &str, options: &[&str]) -> bool {
    options.iter().any(|option| selected.starts_with(option))
}

/// The key that moves a menu one step closer to an accepted option, read from this frame.
pub fn choose_next_key(text: &str, answer: &Choose) -> Option<ScreenKey> {
    choose_compact(&compact_screen_text(text), answer)
}

pub(super) fn selected_option(text: &str, answer: &Choose) -> Option<&'static str> {
    let compact = compact_screen_text(text);
    let (selected, _) = selected(&compact, answer.mark())?;
    answer
        .accept
        .iter()
        .chain(answer.decline)
        .copied()
        .find(|option| selected.starts_with(*option))
}

fn choose_compact(compact: &str, answer: &Choose) -> Option<ScreenKey> {
    let (selected, at) = selected(compact, answer.mark())?;
    if on_any(selected, answer.accept) {
        return Some(ScreenKey::Confirm);
    }
    if !on_any(selected, answer.decline) {
        return None;
    }
    if answer
        .accept
        .iter()
        .any(|option| compact[at..].contains(option))
    {
        return Some(ScreenKey::Down);
    }
    // `lastIndexOf(option, at) >= 0`: an occurrence starting at or before the mark.
    answer
        .accept
        .iter()
        .any(|option| compact.find(option).is_some_and(|start| start <= at))
        .then_some(ScreenKey::Up)
}

fn continue_compact(compact: &str, anchor: &str) -> Option<ScreenKey> {
    let at = compact.rfind(anchor)?;
    CONTINUE_TAIL
        .is_match(&compact[at + anchor.len()..])
        .then_some(ScreenKey::Confirm)
}

fn selection_on(compact: &str, options: &[&str], mark: &str) -> bool {
    selected(compact, mark).is_some_and(|(selected, _)| on_any(selected, options))
}

fn codex_sign_in_live(compact: &str) -> bool {
    const PROMPT: &str = "pressentertocontinue";
    const TIMEOUT: &str = "deviceauthtimedoutafter15minutes";
    let Some(menu) = compact.strip_suffix(TIMEOUT) else {
        return continue_compact(compact, PROMPT).is_some();
    };
    continue_compact(menu, PROMPT).is_some() && selection_on(menu, &["signinwithdevicecode"], ">")
}

/// The frame shows this row's own widget. Never a reason to type.
fn screen_live(compact: &str, answer: &ScreenAnswer) -> bool {
    match answer {
        ScreenAnswer::Choose(choose) => {
            let options: Vec<&str> = choose
                .accept
                .iter()
                .chain(choose.decline)
                .copied()
                .collect();
            selection_on(compact, &options, choose.mark())
        }
        ScreenAnswer::Continue { anchor }
        | ScreenAnswer::Report {
            live: Liveness::Prompt(anchor),
            ..
        } => continue_compact(compact, anchor).is_some(),
        ScreenAnswer::Report {
            live: Liveness::Selection(options),
            ..
        } => selection_on(compact, options, SELECTION_MARK),
        ScreenAnswer::Report {
            live: Liveness::CodexSignIn,
            ..
        } => codex_sign_in_live(compact),
    }
}

fn composer_visible(compact: &str, composer_mark: Option<&str>) -> bool {
    let mark = composer_mark.map(compact_screen_text).unwrap_or_default();
    units(&mark) >= 3 && compact.contains(&mark)
}

/// Whether this text shows the CLI's composer mark.
pub fn shows_composer(text: &str, composer_mark: Option<&str>) -> bool {
    composer_visible(&compact_screen_text(text), composer_mark)
}

/// The known screen this text shows and the key that answers it; `None` when no row fits,
/// when a row's words are there but its widget is not live, or when the composer shows.
pub fn read_provider_screen(text: &str, options: &ScreenReadOptions<'_>) -> Option<ScreenReading> {
    let compact = compact_screen_text(text);
    if composer_visible(&compact, options.composer_mark) {
        return None;
    }
    let mut best: Option<(usize, ScreenReading)> = None;
    for screen in &PROVIDER_SCREENS {
        let answer = standing_answer(screen, options.cross_account);
        let Some(at) = marker_position(&compact, screen) else {
            continue;
        };
        if best.as_ref().is_some_and(|(best_at, _)| at <= *best_at) {
            continue;
        }
        let key = match &answer {
            ScreenAnswer::Choose(choose) => choose_compact(&compact, choose),
            ScreenAnswer::Continue { anchor } => continue_compact(&compact, anchor),
            ScreenAnswer::Report { .. } => None,
        };
        if key.is_none() && !matches!(answer, ScreenAnswer::Report { .. }) {
            continue;
        }
        let live = screen_live(&compact, &answer);
        best = Some((
            at,
            ScreenReading {
                screen,
                answer,
                key,
                live,
            },
        ));
    }
    best.map(|(_, reading)| reading)
}

/// The known screen a session short of its composer shows, named on its words where its
/// widget cannot be read. Never a reason to type: `key` is set only where
/// [`read_provider_screen`] would answer.
pub fn name_provider_screen(text: &str, options: &ScreenReadOptions<'_>) -> Option<ScreenReading> {
    if let Some(reading) = read_provider_screen(text, options) {
        return Some(reading);
    }
    let compact = compact_screen_text(text);
    if composer_visible(&compact, options.composer_mark) {
        return None;
    }
    let mut best: Option<(usize, ScreenReading)> = None;
    for screen in &PROVIDER_SCREENS {
        let Some(at) = marker_position(&compact, screen) else {
            continue;
        };
        if best.as_ref().is_some_and(|(best_at, _)| at <= *best_at) {
            continue;
        }
        let live = screen_live(&compact, &screen.answer);
        let reading = ScreenReading {
            screen,
            answer: screen.answer,
            key: None,
            live,
        };
        best = Some((at, reading));
    }
    best.map(|(_, reading)| reading)
}

/// Whether the frame shows a composer by its shape: a row starting with the CLI's own
/// glyph, or for Claude's `❯` (also its menus' mark) the last such row with a rule under it.
pub fn shows_composer_row(text: &str, glyph: Option<&str>) -> bool {
    let glyph = glyph.unwrap_or(SELECTION_MARK);
    let plain = plain_screen(text);
    let rows: Vec<&str> = plain.split('\n').map(trim).collect();
    if glyph != SELECTION_MARK {
        return !glyph.is_empty() && rows.iter().any(|row| row.starts_with(glyph));
    }
    rows.iter()
        .rposition(|row| row.starts_with(SELECTION_MARK))
        .is_some_and(|last| rows[last + 1..].iter().any(|row| RULE_ROW.is_match(row)))
}
