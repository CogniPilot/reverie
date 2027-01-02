use super::*;
use std::time::Duration;

fn prompt() -> Vec<u16> {
    "Choice\nEnter to confirm · Esc to cancel"
        .encode_utf16()
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_stopped_timer_cannot_wake_and_a_current_scan_retains_its_original_deadline() {
    let mut watch = DialogWatch::default();
    let stopped = watch.schedule_scan().unwrap();
    let deadline = watch.deadline(stopped.id()).unwrap();
    watch.stop();
    assert!(!deadline.wait().await);
    assert!(watch.poll(stopped.id(), false).is_none());
    let current = watch.schedule_scan().unwrap();
    assert!(watch.schedule_scan().is_none());
    let deadline = watch.deadline(current.id()).unwrap();
    tokio::time::advance(Duration::from_millis(current.delay_ms())).await;
    assert!(deadline.wait().await);
    let polled = watch.poll(current.id(), false).unwrap();
    assert!(polled.next.is_some());
    assert!(polled.capture.is_some());
    assert!(watch.poll(current.id(), false).is_none());
}

#[test]
fn unavailable_screens_preserve_evidence_and_invalid_or_oversized_screens_keep_legacy_decoding() {
    for invalid in [vec![0xd800], vec![b'x' as u16; MAX_SCREEN_UNITS + 1]] {
        let mut watch = DialogWatch::default();
        let capture = watch.begin_capture().unwrap();
        assert!(watch.complete_capture(capture, Some(&prompt()), false));
        let capture = watch.begin_capture().unwrap();
        assert!(!watch.complete_capture(capture, None, false));
        assert!(watch.footer().is_some());
        let capture = watch.begin_capture().unwrap();
        assert!(watch.complete_capture(capture, Some(&invalid), false));
        assert!(watch.footer().is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn rejecting_an_old_result_cannot_cancel_a_new_capture_or_deadline() {
    let mut watch = DialogWatch::default();
    let original = watch.schedule_scan().unwrap();
    let poll = watch.poll(original.id(), false).unwrap();
    let next = poll.next.unwrap();
    let newer_capture = watch.begin_capture().unwrap();
    watch.release_unreceived(Some(original.id()), poll.capture);
    assert!(watch.deadline(next.id()).unwrap().active());
    assert!(watch.complete_capture(newer_capture, Some(&prompt()), false));
    let input = watch.schedule_after_input().unwrap();
    let deadline = watch.deadline(input.id()).unwrap();
    watch.discard_capture();
    assert!(!deadline.wait().await);
    assert!(watch.deadline(next.id()).unwrap().active());
}
