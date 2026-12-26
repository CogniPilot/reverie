use super::*;

fn project(full: bool, lines: &[&str]) -> Value {
    let mut projection = Projection::new(full);
    for line in lines {
        projection.consume(line);
    }
    projection.finish()
}

fn field<'a>(record: &'a Value, name: &str) -> &'a Value {
    object(Some(record)).unwrap().get(name).unwrap()
}

fn messages(result: &Value) -> &[Value] {
    let Value::Array(cards) = field(result, "messages") else {
        panic!("expected messages");
    };
    cards
}

#[test]
fn cancels_exactly_one_legacy_twin_per_event_backed_prompt() {
    let lines = [
        r#"{"type":"response_item","timestamp":"legacy-twin","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"keep going"}]}}"#,
        r#"{"type":"response_item","timestamp":"answer-one","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"part one"}]}}"#,
        r#"{"type":"event_msg","timestamp":"user-event","payload":{"type":"user_message","message":" keep going "}}"#,
        r#"{"type":"response_item","timestamp":"older-client","payload":{"type":"message","role":"user","content":"keep going"}}"#,
        r#"{"type":"response_item","timestamp":"answer-two","payload":{"type":"message","role":"assistant","content":"part two"}}"#,
    ];
    let result = project(true, &lines);
    let cards = messages(&result);
    assert_eq!(cards.len(), 4);
    assert_eq!(field(&cards[0], "text"), &string("part one"));
    assert_eq!(field(&cards[1], "timestamp"), &string("user-event"));
    assert_eq!(field(&cards[2], "timestamp"), &string("older-client"));
    assert_eq!(field(&result, "text"), &string("part two"));
    assert_eq!(field(&result, "timestamp"), &string("answer-two"));
}

#[test]
fn keeps_image_turns_and_skips_injected_context() {
    let lines = [
        r#"{"type":"event_msg","payload":{"type":"user_message","message":" <environment_context> ","images":[{}]}}"#,
        r#"{"type":"event_msg","payload":{"type":"user_message","images":[{}],"local_images":[{},{}]}}"#,
        r#"{"type":"event_msg","payload":{"type":"user_message","message":"seen","local_images":[{}]}}"#,
        r#"{"type":"response_item","payload":{"type":"message","role":"user","content":"  # OPTIONS\nignored "}}"#,
        r##"{"type":"response_item","payload":{"type":"message","role":"user","content":"# OptionsBuilder"}}"##,
    ];
    let result = project(true, &lines);
    let cards = messages(&result);
    assert_eq!(cards.len(), 3);
    assert_eq!(field(&cards[0], "text"), &string("*[image ×3]*"));
    assert_eq!(field(&cards[1], "text"), &string("seen\n\n*[image ×1]*"));
    assert_eq!(field(&cards[2], "text"), &string("# OptionsBuilder"));
}

#[test]
fn brief_keeps_the_exact_latest_assistant_row_and_omits_history() {
    let lines = [
        "null",
        r#"{"type":"response_item","timestamp":"original","payload":{"type":"message","role":"assistant","content":[{"type":"text","text":"  exact \ud800"},{"type":"output_text","text":"  "}]}}"#,
        r#"{"type":"event_msg","payload":{"type":"user_message","message":"next question"}}"#,
        r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"reasoning","text":"hidden"}]}}"#,
        "{",
    ];
    let result = project(false, &lines);
    let expected = "  exact "
        .encode_utf16()
        .chain([0xd800])
        .chain("\n\n  ".encode_utf16())
        .collect();
    assert_eq!(field(&result, "text"), &Value::String(expected));
    assert_eq!(field(&result, "timestamp"), &string("original"));
    assert!(object(Some(&result)).unwrap().get("messages").is_none());
}
