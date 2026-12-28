use super::*;
use reverie_core::subagent_sources::AgentRegistration;
use serde_json::{Value as Wire, json};

fn open() -> (SubagentSources, ReadClaim) {
    let mut sources = SubagentSources::default();
    let row = sources
        .register_agent(AgentRegistration {
            agent_id: vec![1],
            session_id: vec![2],
            file_path: vec![3],
            project_hash: vec![4],
            started_at: vec![5],
            last_activity_at: 1.0,
            file_size: 0.0,
            description: None,
            metadata: false,
        })
        .unwrap()
        .row;
    let claim = sources
        .begin_read(&row.info.file_path, row.generation)
        .unwrap();
    (sources, claim)
}

fn payload(event: &Event) -> Wire {
    serde_json::from_str(&event.body).unwrap()
}

fn record(who: &str, content: Wire) -> Entry {
    Entry::parse(
        &json!({
            "type": who, "agentId": "spoof", "sessionId": "spoof", "timestamp": "now",
            "message": {"content":content}
        })
        .to_string(),
    )
    .unwrap()
}

fn publish(sources: &mut SubagentSources, claim: &ReadClaim, entry: Entry) -> Publication {
    entry.publish(sources, claim, 17.0).unwrap()
}

#[test]
fn caller_supplied_identity_is_ignored_and_retired_readers_change_nothing() {
    let (mut sources, first) = open();
    let message = || record("assistant", json!("  hello "));
    let seen = publish(&mut sources, &first, message());
    assert_eq!(seen.agent, [1]);
    assert_eq!(seen.session, [2]);
    assert_eq!(seen.timestamp, Some("now".encode_utf16().collect()));
    assert_eq!(
        payload(&seen.events[0]),
        json!({"role":"assistant", "text":"hello"})
    );
    first.finish(&mut sources, Some(27.0)).unwrap();
    let generation = sources.agent(&[1]).unwrap().generation;
    let next = sources.begin_read(&[3], generation).unwrap();
    assert!(message().publish(&mut sources, &first, 29.0).is_none());
    assert_eq!(sources.agent(&[1]).unwrap().entry_count, 1);
    let (mut other, _) = open();
    assert!(message().publish(&mut other, &next, 30.0).is_none());
    assert_eq!(other.agent(&[1]).unwrap().entry_count, 0);
    sources.clear();
    assert!(message().publish(&mut sources, &next, 31.0).is_none());
}

#[test]
fn links_each_result_once_in_physical_order_across_roles() {
    let (mut sources, claim) = open();
    let tools = json!([
        {"type":"tool_use","id":"t","name":"Read","input":{"query":"x".repeat(150),"opts":{"a":1}}},
        {"type":"tool_result","tool_use_id":"t","content":"first"},
        {"type":"tool_use","id":"t","name":"Write"},
        {"type":"text","text":"done"}
    ]);
    let seen = publish(&mut sources, &claim, record("assistant", tools));
    assert_eq!(
        seen.events.iter().map(|e| e.event).collect::<Vec<_>>(),
        [
            "subagent:tool_call",
            "subagent:tool_result",
            "subagent:tool_call",
            "subagent:message"
        ]
    );
    assert_eq!(seen.events[1].tool, Some("Read".encode_utf16().collect()));
    let call = payload(&seen.events[0]);
    assert_eq!(call["input"]["query"], format!("{}...", "x".repeat(100)));
    assert_eq!(call["fullInput"]["query"], "x".repeat(150));
    assert_eq!(call["input"]["opts"], json!({"a":1}));
    let reply = json!({"type":"tool_result","tool_use_id":"t","is_error":true,
        "content":[{"type":"text","text":"😀"},{"type":"image","text":"ignore"},
                   {"type":"text","text":""},{"type":"text","text":"a".repeat(800)}]});
    let replies = publish(&mut sources, &claim, record("user", json!([reply, reply])));
    assert_eq!(
        replies.events[0].tool,
        Some("Write".encode_utf16().collect())
    );
    assert!(replies.events[1].tool.is_none());
    assert!(replies.opening_title.is_none());
    assert_eq!(
        payload(&replies.events[0]),
        json!({"toolUseId":"t","preview":format!("😀\n{}", "a".repeat(497)),
        "contentLength":803, "isError":true})
    );
    assert_eq!(sources.pending_tool_calls(), 0);
    assert_eq!(sources.agent(&[1]).unwrap().tool_call_count, 2);
}

#[test]
fn keeps_the_first_model_and_ignores_malformed_content_without_losing_siblings() {
    let (mut sources, claim) = open();
    assert!(Entry::parse("{").is_none());
    let line = r#"{"type":"assistant","message":{"model":"claude-opus-test",
       "usage":{"input_tokens":11,"output_tokens":9},"content":[null,
         {"type":"tool_use","name":true},{"type":"tool_result","tool_use_id":[]},
         {"type":"text","text":"Hi"}]}}"#;
    let result = publish(&mut sources, &claim, Entry::parse(line).unwrap());
    assert_eq!(result.update.unwrap().model_short(), Some("opus"));
    assert_eq!(result.events.len(), 1);
    let next = Entry::parse(&line.replace("opus", "haiku")).unwrap();
    assert!(publish(&mut sources, &claim, next).update.is_none());
    let bad = Entry::parse(
        r#"{"type":"user","message":{"usage":{"input_tokens":-1,"output_tokens":"8"}}}"#,
    );
    publish(&mut sources, &claim, bad.unwrap());
    let agent = sources.agent(&[1]).unwrap();
    assert_eq!(agent.model_short(), Some("opus"));
    assert_eq!(
        (agent.input_tokens, agent.output_tokens),
        (Some(22.0), Some(18.0))
    );
    assert_eq!((agent.entry_count, agent.tool_call_count), (3, 0));
}

#[test]
fn previews_match_javascript_code_units_including_partial_pairs() {
    let (mut sources, claim) = open();
    let long = format!("{}🌱", "a".repeat(499));
    let printed = publish(&mut sources, &claim, record("assistant", json!(long)));
    assert!(printed.events[0].body.contains("\\ud83c"));
    let request = publish(&mut sources, &claim, record("user", json!(long)));
    assert!(request.events.is_empty());
    assert_eq!(request.opening_title.unwrap(), vec![u16::from(b'a'); 45]);
    let short = publish(
        &mut sources,
        &claim,
        record("user", json!("\u{feff}  text  ")),
    );
    assert_eq!(short.opening_title, Some("text".encode_utf16().collect()));
    assert_eq!(payload(&short.events[0])["text"], "text");
}

#[test]
fn progress_has_only_the_original_display_fields() {
    let (mut sources, claim) = open();
    let entry = Entry::parse(
        r#"{"type":"progress","data":{"type":"query_update","hookEvent":"PostToolUse",
        "tool_name":"Read","query":"sample","resultCount":0,"secret":"omit"}}"#,
    );
    let progress = publish(&mut sources, &claim, entry.unwrap());
    assert_eq!(progress.events[0].event, "subagent:progress");
    assert_eq!(
        payload(&progress.events[0]),
        json!({"progressType":"query_update",
        "hookEvent":"PostToolUse","hookName":"PostToolUse:Read","query":"sample","resultCount":0})
    );
}
