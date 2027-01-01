use super::*;
use reverie_core::session_terminal::{PanePlacement, office_text::OFFICE_SWEEP_MS};

fn terminal() -> SessionTerminal {
    SessionTerminal::new(PanePlacement::Local, false, false, false)
}

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[tokio::test(start_paused = true)]
async fn observations_keep_the_original_timer_and_pace_only_recorded_lines() {
    let mut sweep = ComposerSweep::default();
    let mut pane = terminal();
    let (id, delay, deadline) = sweep
        .note_text(&mut pane, &text("first"), false, 0)
        .unwrap()
        .into_parts();
    assert_eq!(delay, OFFICE_SWEEP_MS);
    assert!(
        sweep
            .note_text(&mut pane, &text("second"), true, 1)
            .is_none()
    );
    assert!(sweep.begin(&mut pane, id + 1, 2).is_none());
    assert!(deadline.active());
    assert!(deadline.wait().await);
    let visit = sweep.begin(&mut pane, id, OFFICE_SWEEP_MS).unwrap();
    assert_eq!(visit.candidate, Some(text("second")));
    assert!(!deadline.active());
    let (next, delay, pending) = sweep
        .finish(&mut pane, id, true, OFFICE_SWEEP_MS)
        .unwrap()
        .into_parts();
    assert_ne!(id, next);
    assert_eq!(delay, 2 * OFFICE_SWEEP_MS);
    assert!(sweep.begin(&mut pane, id, OFFICE_SWEEP_MS).is_none());
    assert!(sweep.finish(&mut pane, id, true, OFFICE_SWEEP_MS).is_none());
    assert!(pending.active());
    assert!(pending.wait().await);
}

#[tokio::test(start_paused = true)]
async fn confirmed_submission_cancels_the_timer_without_repeating_the_line() {
    let mut sweep = ComposerSweep::default();
    let mut pane = terminal();
    let line = text("recorded line");
    let (id, _, deadline) = sweep
        .note_text(&mut pane, &line, false, 0)
        .unwrap()
        .into_parts();
    assert!(sweep.note_outcome(&mut pane, &line, true, 1).is_none());
    assert!(!deadline.wait().await);
    assert_eq!(pane.office_composer_count(1), 0);
    assert!(sweep.begin(&mut pane, id, OFFICE_SWEEP_MS).is_none());
    assert!(sweep.finish(&mut pane, id, true, OFFICE_SWEEP_MS).is_none());
}

#[tokio::test(start_paused = true)]
async fn uncertain_submission_keeps_one_observation_until_canceled() {
    let mut sweep = ComposerSweep::default();
    let mut pane = terminal();
    let line = text("unsent line");
    let (id, _, deadline) = sweep
        .note_text(&mut pane, &line, false, 0)
        .unwrap()
        .into_parts();
    assert!(sweep.note_outcome(&mut pane, &line, false, 1).is_none());
    assert!(deadline.active());
    assert_eq!(pane.office_composer_count(1), 1);
    sweep.cancel(&mut pane);
    assert!(!deadline.wait().await);
    assert!(sweep.begin(&mut pane, id, OFFICE_SWEEP_MS).is_none());
    assert_eq!(pane.office_composer_count(OFFICE_SWEEP_MS), 1);
}

#[tokio::test(start_paused = true)]
async fn stopping_or_dropping_the_owner_never_produces_a_candidate() {
    let mut sweep = ComposerSweep::default();
    let mut pane = terminal();
    let (id, _, deadline) = sweep
        .note_text(&mut pane, &text("owned"), false, 0)
        .unwrap()
        .into_parts();
    pane.mark_stopped();
    assert!(sweep.begin(&mut pane, id, OFFICE_SWEEP_MS).is_none());
    drop(sweep);
    assert!(!deadline.wait().await);
}
