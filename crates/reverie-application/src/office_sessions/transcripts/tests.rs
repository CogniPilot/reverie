use super::*;
use crate::test_process::fixture_directory;
use std::{fs, io::Write, path::Path};

fn append(path: &Path, bytes: &[u8]) {
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[test]
fn skips_old_entries_and_keeps_a_partial_line_until_its_append() {
    let root = fixture_directory("transcript-append");
    let path = root.join("session.jsonl");
    fs::write(&path, b"{\"type\":\"result\"}\n").unwrap();
    let mut transcript = Transcript::attach(path.clone());
    assert!(transcript.scan().unwrap().is_empty());
    append(&path, br#"{"type":"user","message":{"content":"re"#);
    assert!(transcript.scan().unwrap().is_empty());
    append(&path, b"view now\"}}\r\nmalformed\r\n");
    assert_eq!(
        transcript.scan().unwrap(),
        [Observation::UserPrompt(text("review now"))]
    );
    assert!(transcript.scan().unwrap().is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn delivers_a_complete_final_record_before_the_line_ending_arrives() {
    let root = fixture_directory("transcript-final-record");
    let path = root.join("session.jsonl");
    let mut transcript = Transcript::attach(path.clone());
    fs::write(&path, br#"{"type":"result"}"#).unwrap();
    assert_eq!(transcript.scan().unwrap(), [Observation::Complete]);
    append(&path, b"\r\n");
    assert!(transcript.scan().unwrap().is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn follows_a_late_file_and_clears_an_original_tool_after_replacement() {
    let root = fixture_directory("transcript-rotation");
    let path = root.join("session.jsonl");
    let mut transcript = Transcript::attach(path.clone());
    assert!(transcript.scan().unwrap().is_empty());
    fs::write(
        &path,
        concat!(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read"}]}}"#,
            "\n",
        ),
    )
    .unwrap();
    assert_eq!(
        transcript.scan().unwrap(),
        [Observation::ToolStart(text("Read"))]
    );
    fs::rename(&path, root.join("original.jsonl")).unwrap();
    fs::write(&path, concat!(
        r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true},{"type":"text","text":"Start here"}]}}"#,
        "\n",
    )).unwrap();
    assert_eq!(
        transcript.scan().unwrap(),
        [Observation::UserPrompt(text("Start here"))]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn delivers_turn_observations_in_order_and_ignores_tool_only_prompts() {
    let root = fixture_directory("transcript-turn");
    let path = root.join("session.jsonl");
    let mut transcript = Transcript::attach(path.clone());
    fs::write(&path, concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"AskUserQuestion"}]}}"#, "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true}]}}"#, "\n",
        r#"{"type":"user","message":{"content":[{"type":"text","text":"keep"},{"type":"text","text":"\ud800"}]}}"#, "\n",
        r#"{"type":"user","message":{"content":" \ufeff "}}"#, "\n",
        r#"{"type":"assistant","message":{"content":"Ready for user approval"}}"#, "\n",
        r#"{"type":"result"}"#, "\n",
    )).unwrap();
    let mut prompt = text("keep ");
    prompt.push(0xd800);
    assert_eq!(
        transcript.scan().unwrap(),
        [
            Observation::ToolStart(text("AskUserQuestion")),
            Observation::PlanMode,
            Observation::ToolEnd {
                tool: text("AskUserQuestion"),
                failed: true
            },
            Observation::UserPrompt(prompt),
            Observation::PlanMode,
            Observation::Complete,
        ]
    );
    fs::remove_dir_all(root).unwrap();
}
