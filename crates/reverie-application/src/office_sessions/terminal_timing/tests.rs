use super::*;
use reverie_core::session_terminal::PanePlacement;

fn terminal() -> SessionTerminal {
    SessionTerminal::new(PanePlacement::Local, false, false, false)
}

#[tokio::test(start_paused = true)]
async fn replacement_and_owner_drop_cancel_only_the_original_launch() {
    let mut timing = TerminalTiming::default();
    let mut pane = terminal();
    let old = timing.arm_shell(&mut pane, 0.).unwrap();
    let current = timing.arm_shell(&mut pane, 0.).unwrap();
    assert!(!old.wait().await);
    assert!(
        timing
            .finish_launch(&mut pane, &old, true, false, false, 500.)
            .is_none()
    );
    assert!(current.wait().await);
    assert!(
        timing
            .finish_launch(&mut pane, &current, true, false, false, 500.)
            .unwrap()
            .announce_idle
    );
    assert!(
        timing
            .finish_launch(&mut pane, &current, true, false, false, 500.)
            .is_none()
    );
    let pending = timing.arm_shell(&mut pane, 500.).unwrap();
    drop(timing);
    assert!(!pending.wait().await);
}

#[tokio::test(start_paused = true)]
async fn inapplicable_replacement_cancels_the_previous_timer() {
    let mut timing = TerminalTiming::default();
    let mut pane = terminal();
    let old = timing.arm_shell(&mut pane, 0.).unwrap();
    assert!(
        timing
            .arm_launch(
                &mut pane,
                LaunchStart {
                    restored: true,
                    external: false,
                    detects_work: true,
                    now: 1000.,
                    monotonic: 0.,
                }
            )
            .is_none()
    );
    assert!(!old.wait().await);
    assert!(
        timing
            .finish_launch(&mut pane, &old, true, false, false, 500.)
            .is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn foreign_and_early_completion_preserve_the_original_launch_timer() {
    let mut timing = TerminalTiming::default();
    let mut pane = terminal();
    let mut other = terminal();
    let settle = timing
        .arm_launch(
            &mut pane,
            LaunchStart {
                restored: false,
                external: true,
                detects_work: true,
                now: 1000.,
                monotonic: 0.,
            },
        )
        .unwrap();
    assert!(
        timing
            .finish_launch(&mut other, &settle, true, false, true, 3000.)
            .is_none()
    );
    assert!(
        timing
            .finish_launch(&mut pane, &settle, true, false, true, 2999.)
            .is_none()
    );
    assert!(settle.wait().await);
    pane.record_submission(2000., 1000.);
    let result = timing
        .finish_launch(&mut pane, &settle, true, false, true, 3000.)
        .unwrap();
    assert!(!result.announce_idle);
    assert!(result.refresh);
}

#[tokio::test(start_paused = true)]
async fn old_compaction_cannot_expire_or_cancel_its_successor() {
    let mut timing = TerminalTiming::default();
    let mut pane = terminal();
    assert!(timing.note_compaction(&mut pane, CompactionReport::Started, 1000., 0.));
    let mut old = timing.arm_compaction(&pane, 0.).unwrap();
    let old_deadline = old.take_deadline().unwrap();
    assert!(old.take_deadline().is_none());
    assert!(timing.arm_compaction(&pane, 0.).is_none());
    assert!(timing.note_compaction(&mut pane, CompactionReport::Interrupted, 1001., 1.));
    assert!(!old_deadline.wait().await);
    assert!(timing.note_compaction(&mut pane, CompactionReport::Started, 1002., 2.));
    let mut current = timing.arm_compaction(&pane, 2.).unwrap();
    assert!(!timing.expire_compaction(&mut pane, &old, 900_002.));
    assert!(!timing.expire_compaction(&mut pane, &current, 900_001.));
    assert!(current.take_deadline().unwrap().wait().await);
    assert!(timing.expire_compaction(&mut pane, &current, 900_002.));
    assert_eq!(pane.compacting_since(), None);
}

#[tokio::test(start_paused = true)]
async fn cancellation_clears_both_deadlines_without_touching_another_session() {
    let mut timing = TerminalTiming::default();
    let mut pane = terminal();
    let launch = timing.arm_shell(&mut pane, 0.).unwrap();
    timing.note_compaction(&mut pane, CompactionReport::Started, 1000., 0.);
    let mut compaction = timing.arm_compaction(&pane, 0.).unwrap();
    let mut other_timing = TerminalTiming::default();
    let mut other = terminal();
    let other_launch = other_timing.arm_shell(&mut other, 0.).unwrap();
    timing.cancel_all();
    assert!(!launch.wait().await);
    assert!(!compaction.take_deadline().unwrap().wait().await);
    assert!(other_launch.wait().await);
}
