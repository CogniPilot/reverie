use super::*;

#[test]
fn probes_are_throttled_and_distinguish_unreadable_from_stale_captures() {
    let mut pane = PaneActivity::default();
    let first = pane.begin_probe(0).expect("initial probe");
    assert_eq!(pane.begin_probe(PANE_PROBE_MIN_INTERVAL_MS), None);
    assert_eq!(
        pane.complete_probe(first, Some(false), Some("1 monitor".into())),
        Some(true)
    );
    assert_eq!(pane.probe_working(), Some(false));
    assert_eq!(pane.begin_probe(PANE_PROBE_MIN_INTERVAL_MS - 1), None);

    let next = pane
        .begin_probe(PANE_PROBE_MIN_INTERVAL_MS)
        .expect("next probe");
    assert_eq!(pane.complete_probe(first, Some(true), None), None);
    assert_eq!(pane.watching(), Some("1 monitor"));
    assert_eq!(pane.complete_probe(next, None, None), Some(true));
    assert_eq!(pane.probe_working(), None);
    assert_eq!(pane.watching(), None);
}

#[test]
fn a_retained_label_changes_only_on_current_pane_evidence() {
    let mut pane = PaneActivity::default();
    let first = pane.begin_probe(0).expect("initial probe");
    assert_eq!(
        pane.complete_probe(first, Some(false), Some("1 monitor".into())),
        Some(true)
    );
    let retired = pane
        .begin_probe(PANE_PROBE_MIN_INTERVAL_MS)
        .expect("pending probe");
    pane.discard_probes();
    let new = pane
        .begin_probe(PANE_PROBE_MIN_INTERVAL_MS)
        .expect("replacement probe");
    pane.cancel_probe(retired);
    assert_eq!(pane.complete_probe(retired, Some(true), None), None);
    assert_eq!(
        pane.complete_probe(new, Some(false), Some("1 monitor".into())),
        Some(false)
    );
    assert_eq!(pane.watching(), Some("1 monitor"));
    pane.clear_watching();
    assert_eq!(pane.watching(), None);
}

#[test]
fn a_turn_starts_once_until_a_confirmed_idle_transition() {
    let mut pane = PaneActivity::default();
    assert!(!pane.working());
    assert!(pane.note_working());
    assert!(!pane.note_working());
    assert!(pane.working());
    pane.note_idle();
    assert!(!pane.working());
    assert!(pane.note_working());
}
