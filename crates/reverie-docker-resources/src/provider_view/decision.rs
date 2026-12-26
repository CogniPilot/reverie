//! Project a captured Claude widget to its closed decision vocabulary.
use reverie_contracts::boxed_provider::DecisionSelection;
use reverie_pane_activity::first_run::{ScreenReadOptions, cross_account_copy_step};

pub(super) fn selection(text: &str, glyph: &str) -> Option<DecisionSelection> {
    let options = ScreenReadOptions {
        composer_mark: Some("shift+tab"),
        composer_glyph: Some(glyph),
        ..ScreenReadOptions::default()
    };
    let step = cross_account_copy_step(text, &options)?;
    DecisionSelection::from_widget(step.screen.id, step.selection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_selected_row_but_ignores_a_quoted_widget_above_the_composer() {
        let screen = "This session belongs to another account.\n\n ❯ 1. Exit Claude Code\n   2. Change login\n   3. Copy to new account and continue\n";
        assert_eq!(selection(screen, "❯"), Some(DecisionSelection::Exit));
        let quoted = format!("{screen}\n────────\n❯ \n────────\n  shift+tab to cycle");
        assert_eq!(selection(&quoted, "❯"), None);
    }
}
