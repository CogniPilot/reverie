use super::*;
use crate::cli_patterns::load_stock;

#[test]
fn idle_confirmation_rechecks_replaced_and_noisy_panes() {
    assert!(matches!(
        confirm_idle(None, 0, 3000, true),
        IdleConfirmation::Recheck
    ));
    assert!(matches!(
        confirm_idle(Some(Some(false)), 1000, 3000, true),
        IdleConfirmation::Recheck
    ));
    assert!(matches!(
        confirm_idle(Some(Some(true)), 0, 3000, true),
        IdleConfirmation::Working
    ));
    assert!(matches!(
        confirm_idle(Some(None), 0, 3000, true),
        IdleConfirmation::AnnounceIdle
    ));
    assert!(matches!(
        confirm_idle(Some(Some(false)), 0, 3000, false),
        IdleConfirmation::AlreadyIdle
    ));
}

#[test]
fn idle_check_requires_quiet_and_reads_only_once_per_timer() {
    let mut check = IdleCheck::default();
    let initial = check.composer_seen().expect("first repaint arms the watch");
    assert_eq!(initial.delay_ms, 2_000);
    assert_eq!(
        check.composer_seen(),
        None,
        "redraw does not postpone the check"
    );
    let Some(IdleCheckStep::Retry(retry)) = check.elapsed(initial.id, 1_500, 2_000) else {
        panic!("noisy pane must retry");
    };
    assert_eq!(retry.delay_ms, IDLE_RECHECK_MS);
    assert_eq!(check.elapsed(initial.id, 0, 4_000), None);
    assert_eq!(check.elapsed(retry.id, 0, 4_000), Some(IdleCheckStep::Read));
    assert_eq!(check.elapsed(retry.id, 0, 4_000), None);
    assert_eq!(check.composer_seen(), None, "capture is still pending");
    let Some(IdleCheckStep::Working(next)) =
        check.observed(retry.id, Some(Some(true)), 0, 4_001, true)
    else {
        panic!("quiet pane has a running tool");
    };
    assert_eq!(next.delay_ms, PANE_PROBE_RECHECK_MS);
    assert_eq!(check.elapsed(next.id, 0, 9_001), Some(IdleCheckStep::Read));
    assert_eq!(
        check.observed(next.id, Some(Some(false)), 0, 9_002, true),
        Some(IdleCheckStep::AnnounceIdle)
    );
    assert_eq!(check.observed(next.id, Some(None), 0, 9_002, true), None);
}

#[test]
fn canceled_idle_capture_cannot_finish_a_replacement_check() {
    let mut check = IdleCheck::default();
    let original = check.composer_seen().expect("original");
    assert_eq!(
        check.elapsed(original.id, 0, 3_000),
        Some(IdleCheckStep::Read)
    );
    check.cancel();
    let replacement = check.composer_seen().expect("replacement");
    assert_ne!(replacement.id, original.id);
    assert_eq!(
        check.observed(original.id, Some(None), 0, 4_000, true),
        None
    );
    assert_eq!(
        check.elapsed(replacement.id, 0, 6_000),
        Some(IdleCheckStep::Read)
    );
    let Some(IdleCheckStep::Retry(next)) = check.observed(replacement.id, None, 0, 6_001, true)
    else {
        panic!("missing pane must retry");
    };
    assert_eq!(next.delay_ms, IDLE_RECHECK_MS);
}

fn stock(id: &str) -> CliScreenPatterns {
    load_stock()
        .expect("stock")
        .into_iter()
        .find(|entry| entry.id == id)
        .expect("entry")
}

#[test]
fn a_streak_spans_continuous_output_only() {
    let first = track_activity_streak(None, 1_000, ACTIVITY_GAP_MS);
    let later = track_activity_streak(Some(first), 3_000, ACTIVITY_GAP_MS);
    assert_eq!(later.started_at, 1_000);
    assert!(is_sustained_activity(Some(later), WORKING_STREAK_MS));
    let fresh = track_activity_streak(Some(later), 5_001, ACTIVITY_GAP_MS);
    assert_eq!(fresh.started_at, 5_001);
    assert!(!is_sustained_activity(Some(fresh), WORKING_STREAK_MS));
    assert!(is_pane_quiet(0, IDLE_SILENCE_MS, IDLE_SILENCE_MS));
    assert!(!is_pane_quiet(1, IDLE_SILENCE_MS, IDLE_SILENCE_MS));
}

#[test]
fn claude_watching_reads_its_footer_chip_and_refuses_an_artifact_monitor() {
    let claude = stock("claude");
    let rule = claude.watching.as_ref().expect("watching");
    let pane = "❯ \n  ⏵⏵ bypass permissions on · 1 monitor · ↓ to manage\n";
    assert_eq!(
        watching_label(Some(pane), rule).as_deref(),
        Some("1 monitor")
    );
    let artifact = "  ⏵⏵ bypass permissions on · 1 Artifact comment monitor · 1 shell\n";
    assert_eq!(watching_label(Some(artifact), rule), None);
    let above = "  · 2 shells\n  ⏵⏵ bypass permissions on\n";
    assert_eq!(watching_label(Some(above), rule), None);
}

#[test]
fn awaiting_reads_only_the_newest_turn_row() {
    let claude = stock("claude");
    let awaiting = claude.awaiting_line.as_ref().expect("awaiting");
    let pane = "✻ Waiting for 1 dynamic workflow to finish\n\n────\n❯ \n────\n";
    assert!(is_awaiting_workers(Some(pane), awaiting, "❯"));
    let stale = "✻ Waiting for 1 dynamic workflow to finish\n● Done.\n────\n❯ \n────\n";
    assert!(!is_awaiting_workers(Some(stale), awaiting, "❯"));
    assert!(pane_working(pane, &claude));
}

#[test]
fn working_falls_back_to_claude_for_a_cli_that_declares_none() {
    let shell = stock("shell");
    assert!(shell.working_line.is_none());
    assert!(pane_working("✻ Thinking… (12s · ↓ 1.2k tokens)", &shell));
    assert!(!pane_working("$ ls", &shell));
    let codex = stock("codex");
    assert!(pane_working("• Working (3s • esc to interrupt)", &codex));
}

#[test]
fn signed_out_reads_the_last_rows_only() {
    assert!(signed_out_pane(Some(
        "❯ \n  Not logged in · Run /login\n\n\n"
    )));
    assert!(signed_out_pane(Some(
        "⎿ Login expired · Please run /login\n❯ "
    )));
    assert!(signed_out_pane(Some(
        "Goal cleared after an unrecoverable error (authentication failed)"
    )));
    assert!(signed_out_pane(Some(
        "\x1b[2mPaste code here if prompted\x1b[0m\n\n"
    )));
    let history = format!("Login expired · Please run /login\n{}", "row\n".repeat(9));
    assert!(!signed_out_pane(Some(&history)));
    assert!(!signed_out_pane(None));
}
