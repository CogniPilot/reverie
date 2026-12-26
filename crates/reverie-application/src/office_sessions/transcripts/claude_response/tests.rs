use super::*;

fn project(context: Context, lines: &[&str]) -> Value {
    let mut projection = Projection::new(context);
    for line in lines {
        projection.consume(line);
    }
    projection.finish()
}

fn field<'a>(record: &'a Value, name: &str) -> &'a Value {
    object(Some(record)).unwrap().get(name).unwrap()
}

#[test]
fn brief_answer_survives_a_later_unanswered_prompt() {
    let result = project(
        Context::Turn,
        &[
            r#"{"type":"user","message":{"content":"first"}}"#,
            r#"{"type":"assistant","message":{"content":"first answer"}}"#,
            r#"{"type":"user","message":{"content":"second"}}"#,
            r#"{"type":"assistant","message":{"content":"part one"}}"#,
            r#"{"type":"assistant","message":{"content":"part one"}}"#,
            r#"{"type":"assistant","timestamp":"latest","message":{"content":"part two"}}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","origin":{"kind":"human"},"commandMode":"prompt","prompt":"next"}}"#,
        ],
    );
    assert_eq!(field(&result, "text"), &string("part two"));
    assert_eq!(field(&result, "timestamp"), &string("latest"));
    let Value::Array(messages) = field(&result, "messages") else {
        panic!("expected messages");
    };
    assert_eq!(messages.len(), 2);
    assert_eq!(field(&messages[0], "text"), &string("part one"));
    assert_eq!(field(&messages[1], "text"), &string("part two"));
    assert_eq!(field(&messages[0], "turn"), &Value::Number(2.0));
    assert_eq!(field(&messages[1], "turn"), &Value::Number(2.0));
}

#[test]
fn includes_turn_zero_and_preserves_utf16_after_javascript_trimming() {
    let lines = [
        "null",
        "{",
        r#"{"isSidechain":true,"type":"assistant","message":{"content":"private fork"}}"#,
        r#"{"type":"assistant","message":{"content":"\ufeff\u00a0\ud800hello "}}"#,
    ];
    let brief = project(Context::Turn, &lines);
    assert_eq!(
        field(&brief, "text"),
        &Value::String([0xd800].into_iter().chain("hello".encode_utf16()).collect())
    );
    let Value::Array(cards) = field(&brief, "messages") else {
        panic!("expected messages");
    };
    assert_eq!(cards.len(), 1);
    assert_eq!(field(&cards[0], "turn"), &Value::Number(0.0));
    let latest = project(Context::Latest, &lines);
    assert_eq!(field(&latest, "text"), field(&brief, "text"));
    assert!(object(Some(&latest)).unwrap().get("messages").is_none());
}

#[test]
fn full_history_keeps_human_queue_entries_and_groups_consecutive_prompts() {
    let result = project(
        Context::Full,
        &[
            r#"{"type":"user","message":{"content":"<Teammate-Message agent>"}}"#,
            r#"{"type":"user","message":{"content":"look up the tests"}}"#,
            r#"{"type":"attachment","timestamp":"outer","attachment":{"type":"queued_command","commandMode":"prompt","origin":{"kind":"human"},"prompt":"run the tests"}}"#,
            r#"{"type":"user","message":{"content":"run the tests"}}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","commandMode":"task-notification","prompt":"internal notification"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking"},{"type":"text","text":"a"},{"type":"text","text":"b"}]}}"#,
        ],
    );
    let Value::Array(cards) = field(&result, "messages") else {
        panic!("expected messages");
    };
    assert_eq!(cards.len(), 3);
    assert_eq!(field(&cards[0], "turn"), &Value::Number(1.0));
    assert_eq!(field(&cards[1], "turn"), &Value::Number(1.0));
    assert_eq!(field(&cards[1], "text"), &string("run the tests"));
    assert_eq!(field(&cards[1], "queued"), &Value::Bool(true));
    assert_eq!(field(&cards[1], "timestamp"), &string("outer"));
    assert_eq!(field(&cards[2], "text"), &string("a\n\nb"));
}

#[test]
fn before_the_first_answer_the_brief_has_no_cards() {
    let result = project(
        Context::Turn,
        &[r#"{"type":"user","message":{"content":"waiting"}}"#],
    );
    assert_eq!(field(&result, "text"), &string(""));
    assert_eq!(field(&result, "messages"), &Value::Array(Vec::new()));
}
