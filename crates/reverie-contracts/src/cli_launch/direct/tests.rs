use super::render_direct_claude;
use crate::cli_launch::claude_preferences;

fn render(request: &str) -> Vec<String> {
    render_direct_claude(request)
        .expect("direct launch")
        .iter()
        .map(|argument| String::from_utf16(argument).expect("plain text argument"))
        .collect()
}

#[test]
fn direct_one_shot_keeps_restricted_modes_and_preserves_prompt_units() {
    let args =
        render(r#"{"kind":"prompt","claudeMode":"auto","model":"opus","prompt":"read notes"}"#);
    assert_eq!(
        args,
        [
            "-p",
            "--verbose",
            "--permission-mode",
            "auto",
            "--output-format",
            "stream-json",
            "--model",
            "opus",
            "read notes"
        ]
    );
    let args = render_direct_claude(r#"{"kind":"prompt","claudeMode":null,"prompt":"a\ud800b"}"#)
        .expect("raw UTF-16 prompt");
    assert_eq!(args.last(), Some(&vec![0x61, 0xd800, 0x62]));
    assert!(!args.iter().any(|argument| {
        argument
            == &"--dangerously-skip-permissions"
                .encode_utf16()
                .collect::<Vec<_>>()
    }));
}

#[test]
fn interactive_uses_one_settings_document_and_a_version_gated_name() {
    let args = render(
        r#"{"kind":"interactive","sessionId":"fixture","claudeMode":"allowedTools","allowedTools":"Read","effort":"ultracode","advisorModel":"opus","sessionName":"--会話","cliVersion":"2.1.224"}"#,
    );
    assert_eq!(
        args,
        [
            "--allowedTools",
            "Read",
            "--session-id",
            "fixture",
            "--settings",
            r#"{"ultracode":true,"advisorModel":"opus"}"#,
            "--name",
            "会話"
        ]
    );
    for unknown in ["2.1.223", "unknown", "3", "2x.1.224"] {
        let request = format!(
            r#"{{"kind":"interactive","sessionId":"fixture","sessionName":"demo","cliVersion":"{unknown}"}}"#
        );
        assert_eq!(render(&request), ["--session-id", "fixture"]);
    }
}

#[test]
fn settings_keep_the_status_command_order_and_the_fixed_boxed_exporter() {
    let status: Vec<_> = "print status".encode_utf16().collect();
    let preferences =
        claude_preferences(Some("max"), Some("sonnet"), Some(&status), false).expect("settings");
    assert_eq!(preferences.effort_level.as_deref(), Some("max"));
    assert_eq!(
        preferences.settings_json.as_deref(),
        Some(
            r#"{"advisorModel":"sonnet","statusLine":{"type":"command","command":"print status"}}"#
        )
    );
    let boxed = claude_preferences(Some("ultracode"), Some("opus"), Some(&status), true)
        .expect("boxed settings");
    let boxed = boxed.settings_json.expect("settings document");
    assert!(boxed.starts_with(r#"{"ultracode":true,"advisorModel":"opus","statusLine":"#));
    assert!(!boxed.contains("print status"));
}
