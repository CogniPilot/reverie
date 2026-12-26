use super::*;

#[test]
fn complete_lines_preserve_the_utf16_and_the_remaining_deadline() {
    let mut output = PromptOutput::default();
    let first = output
        .push(&[0x61, 0xd800])
        .deadline
        .expect("pending fragment");
    assert_eq!(first.delay_ms, 100);
    let second = output.push(&[0xdc00, 0x0d, NEWLINE, 0x62]);
    assert_eq!(second.lines, [vec![0x61, 0xd800, 0xdc00, 0x0d]]);
    assert!(second.deadline.is_none());
    assert_eq!(output.elapsed(first.id), Some(vec![0x62]));
    assert_eq!(output.elapsed(first.id), None);
}

#[test]
fn finishing_retires_a_pending_tail_without_flushing_the_next_run() {
    let mut output = PromptOutput::default();
    let old = output.push(&[0x61]).deadline.expect("first run");
    assert_eq!(output.finish(), Some(vec![0x61]));
    let new = output.push(&[0x62]).deadline.expect("second run");
    assert_eq!(output.elapsed(old.id), None);
    assert_eq!(output.elapsed(new.id), Some(vec![0x62]));
}

#[test]
fn an_oversized_batch_is_returned_once_as_raw_text() {
    let mut output = PromptOutput::default();
    let old = output.push(&[0x61]).deadline.expect("partial line");
    let overflow = output.push(&vec![0x62; MAX_OUTPUT_UNITS]);
    assert!(overflow.lines.is_empty());
    assert!(overflow.deadline.is_none());
    let raw = overflow.overflow.expect("raw output");
    assert_eq!(raw.len(), MAX_OUTPUT_UNITS + 2);
    assert_eq!(raw.first(), Some(&0x61));
    assert_eq!(raw.last(), Some(&NEWLINE));
    assert_eq!(output.elapsed(old.id), None);
}
