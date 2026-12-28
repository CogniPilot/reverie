use super::*;
use reverie_contracts::terminal_lane_v1::{MAX_PART, split};

#[test]
#[ignore = "CI timing for the Rust side of a large pane transfer"]
fn large_pane_transfers_stay_under_one_second() {
    let owner = HeldTexts::default();
    let mut slowest = std::time::Duration::ZERO;
    println!("\n| Pane bytes | Parts | Transfer ms |");
    println!("| ---: | ---: | ---: |");
    for bytes in [1 << 20, 8 << 20, 16 << 20, 32 << 20] {
        let text = "a".repeat(bytes);
        let start = std::time::Instant::now();
        let mut part = owner.part(text);
        let mut total = 0;
        let mut count = 0;
        loop {
            count += 1;
            total += part.part.len();
            let Some(id) = part.rest else { break };
            let Ok(Outcome::Text(Some(next))) = owner.take(id) else {
                panic!("lost a pane segment")
            };
            part = next;
        }
        let elapsed = start.elapsed();
        assert_eq!(total, bytes);
        assert_eq!(count, bytes.div_ceil(MAX_PART));
        assert_eq!(owner.texts().bytes(), 0);
        slowest = slowest.max(elapsed);
        println!(
            "| {bytes} | {count} | {:.3} |",
            elapsed.as_secs_f64() * 1000.0
        );
    }
    assert!(
        slowest <= std::time::Duration::from_secs(1),
        "slowest pane transfer took {slowest:?}"
    );
}

#[test]
fn long_frame_parts_release_consumed_storage_and_each_handle_is_single_use() {
    let owner = HeldTexts::default();
    let text = format!("{}🙂\r\n", "x".repeat(MAX_PART - 1)).repeat(128);
    let Outcome::Frame { text: mut part, .. } = owner.answer(Outcome::Frame {
        geometry: None,
        text: whole(text.clone()),
    }) else {
        panic!("expected a pane frame")
    };
    let mut remaining = text.as_str();
    let mut allocated = 0;
    loop {
        let (expected, rest) = split(remaining);
        assert_eq!(part.part, expected);
        allocated += part.part.capacity();
        remaining = rest;
        assert_eq!(owner.texts().bytes(), remaining.len());
        let Some(handle) = part.rest else { break };
        let Ok(Outcome::Text(Some(next))) = owner.take(handle) else {
            panic!("missing response part")
        };
        assert_eq!(owner.take(handle), Err(Refusal::INVALID));
        part = next;
    }
    assert!(remaining.is_empty());
    assert!(
        allocated <= text.len() * 2,
        "sent {allocated} bytes of storage for {} bytes",
        text.len()
    );
}

#[test]
fn a_remaining_part_can_be_appended_and_used_once_as_an_effect() {
    let owner = HeldTexts::default();
    let first = "x".repeat(MAX_PART);
    let held = owner.part(format!("{first}{first}🙂")).rest.unwrap();
    assert_eq!(owner.hold("!".into(), Some(held)), Ok(Outcome::Held(held)));
    let effect = || Effect::TeammateInput {
        name: name(),
        pane: "%0".into(),
        text: Text::Held { held },
    };
    let Effect::TeammateInput { text, .. } = owner.resolve(effect()).unwrap() else {
        panic!("expected teammate input")
    };
    assert_eq!(text, Text::Inline(format!("{first}🙂!")));
    assert_eq!(owner.resolve(effect()), Err(Refusal::INVALID));
    assert_eq!(owner.texts().bytes(), 0);
}

#[test]
fn the_byte_limit_counts_only_unsent_parts_and_evicts_the_oldest() {
    let owner = HeldTexts::default();
    let Ok(Outcome::Held(older)) = owner.hold("a".into(), None) else {
        panic!("older text should fit")
    };
    let frame = owner.part("b".repeat(MAX_HELD_BYTES + MAX_PART - 1));
    assert_eq!(owner.texts().bytes(), MAX_HELD_BYTES);
    let Ok(Outcome::Held(later)) = owner.hold("c".into(), None) else {
        panic!("newer text should replace the oldest")
    };
    assert_eq!(owner.take(older), Err(Refusal::INVALID));
    let Ok(Outcome::Text(Some(next))) = owner.take(frame.rest.unwrap()) else {
        panic!("the frame should still be available")
    };
    assert_eq!(next.part, "b".repeat(MAX_PART));
    assert_eq!(owner.texts().bytes(), MAX_HELD_BYTES - MAX_PART);
    assert_eq!(
        owner.take(later),
        Ok(Outcome::Text(Some(whole("c".into()))))
    );
}

#[test]
fn tiny_uploads_return_together_and_empty_answers_do_not_reserve_storage() {
    let owner = HeldTexts::default();
    assert_eq!(owner.part(String::new()), whole(String::new()));
    let Ok(Outcome::Held(id)) = owner.hold("first".into(), None) else {
        panic!("first part missing")
    };
    assert_eq!(
        owner.hold(" second".into(), Some(id)),
        Ok(Outcome::Held(id))
    );
    assert_eq!(
        owner.take(id),
        Ok(Outcome::Text(Some(whole("first second".into()))))
    );
    assert!(owner.texts().texts.is_empty());
}
