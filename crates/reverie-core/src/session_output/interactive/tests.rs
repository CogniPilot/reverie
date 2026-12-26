use super::*;

#[test]
fn the_first_chunk_runs_now_and_later_chunks_share_a_deadline() {
    let mut output = InteractiveOutput::default();
    let Some(InteractiveBatch::Parse(text)) = output.push(&[1], 0.) else {
        panic!("first chunk was deferred");
    };
    assert_eq!(text, [1]);
    let Some(InteractiveBatch::Wait(ticket)) = output.push(&[0xd800], 40.) else {
        panic!("missing deadline");
    };
    assert_eq!(ticket.delay_ms, 110);
    assert!(output.push(&[0xdc00], 80.).is_none());
    assert_eq!(output.elapsed(ticket.id, 150.), Some(vec![0xd800, 0xdc00]));
    assert_eq!(output.elapsed(ticket.id, 200.), None);
}

#[test]
fn a_ready_chunk_takes_the_batch_and_retires_the_old_callback() {
    let mut output = InteractiveOutput::default();
    assert!(matches!(
        output.push(&[1], 50.),
        Some(InteractiveBatch::Parse(_))
    ));
    let Some(InteractiveBatch::Wait(old)) = output.push(&[2], 51.) else {
        panic!("missing deadline");
    };
    let Some(InteractiveBatch::Parse(text)) = output.push(&[3], 200.) else {
        panic!("ready chunk was deferred");
    };
    assert_eq!(text, [2, 3]);
    assert_eq!(output.elapsed(old.id, 201.), None);
}

#[test]
fn a_replaced_client_gets_a_fresh_window_and_only_the_bounded_suffix() {
    let mut output = InteractiveOutput::default();
    assert!(matches!(
        output.push(&[1], 50.),
        Some(InteractiveBatch::Parse(_))
    ));
    let Some(InteractiveBatch::Wait(old)) = output.push(&[2], 51.) else {
        panic!("missing first deadline");
    };
    output.discard();
    assert!(matches!(
        output.push(&[3], 52.),
        Some(InteractiveBatch::Parse(_))
    ));
    let large = vec![4; MAX_OUTPUT_UNITS];
    let Some(InteractiveBatch::Wait(new)) = output.push(&large, 53.) else {
        panic!("missing replacement deadline");
    };
    assert!(output.push(&[5], 54.).is_none());
    assert_eq!(output.elapsed(old.id, 200.), None);
    let text = output.elapsed(new.id, 400.).expect("current batch");
    assert_eq!(text.len(), RETAINED_UNITS);
    assert_eq!(text.last(), Some(&5));
    assert!(text[..text.len() - 1].iter().all(|&unit| unit == 4));
}
