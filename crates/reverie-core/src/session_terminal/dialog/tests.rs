use super::*;

const PROMPT: &str = "Selection\nEnter to confirm · Esc to cancel";
const COMPOSER: &str = "Result\n❯ ";

#[test]
fn missing_capture_preserves_the_dialog_until_current_evidence_clears_it() {
    let mut watch = PaneDialogWatch::default();
    assert!(watch.observe(Some(PROMPT), false));
    let capture = watch.begin_capture().expect("capture");
    assert!(!watch.complete_capture(capture, None, false));
    assert!(watch.footer().is_some());
    let capture = watch.begin_capture().expect("next capture");
    assert!(watch.complete_capture(capture, Some(COMPOSER), false));
    assert_eq!(watch.footer(), None);
}

#[test]
fn superseded_read_and_input_timer_cannot_restore_an_old_dialog() {
    let mut watch = PaneDialogWatch::default();
    let periodic = watch.arm(DialogWake::Scan).expect("periodic watch");
    assert_eq!(watch.arm(DialogWake::Scan), None);
    assert_eq!(watch.arm(DialogWake::AfterInput), None);
    assert!(watch.observe(Some(PROMPT), false));
    let after_input = watch.arm(DialogWake::AfterInput).expect("dialog recheck");
    assert_eq!(watch.arm(DialogWake::AfterInput), None);
    let retired_capture = watch.begin_capture().expect("retiring capture");
    watch.discard_capture();
    assert_eq!(watch.take_timer(after_input), None);
    assert_eq!(watch.take_timer(periodic), Some(DialogWake::Scan));
    assert_eq!(watch.take_timer(periodic), None);
    let current = watch.begin_capture().expect("current capture");
    assert!(!watch.complete_capture(retired_capture, Some(PROMPT), false));
    assert!(watch.complete_capture(current, Some(COMPOSER), false));
    assert_eq!(watch.footer(), None);
}

#[test]
fn new_working_observation_disowns_an_earlier_dialog_capture() {
    let mut watch = PaneDialogWatch::default();
    assert!(watch.observe(Some(PROMPT), false));
    let older = watch.begin_capture().expect("earlier capture");
    assert!(watch.observe(None, true));
    assert!(!watch.complete_capture(older, Some(PROMPT), false));
    assert_eq!(watch.footer(), None);
}
