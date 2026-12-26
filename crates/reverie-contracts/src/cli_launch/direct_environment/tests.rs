use super::{DirectEnvironment, render_direct_environment};
use serde_json::Value;

fn render(launch: &str, inherited: &str) -> Value {
    let launch: DirectEnvironment =
        serde_json::from_str(launch).expect("direct environment request");
    let rendered = render_direct_environment(inherited, launch).expect("direct environment");
    serde_json::from_str(&rendered).expect("environment JSON")
}

#[test]
fn direct_claude_applies_registry_edits_then_reserves_provider_identity() {
    let env = render(
        r#"{"kind":"claude","sessionId":"owned","hookSecretFile":"/fixture/hook-secret","path":"/fixture/bin","cli":{"unset":["CLAUDECODE","REVERIE_API_URL"],"exports":[{"name":"REVERIE_SESSION_ID","value":"older"},{"name":"LANG","value":"override"}]}}"#,
        r#"{"REVERIE_API_URL":"https://office.example","CLAUDECODE":"1","KEEP":"yes"}"#,
    );
    assert_eq!(env["LANG"], "override");
    assert_eq!(env["LC_ALL"], "C.UTF-8");
    assert_eq!(env["REVERIE_SESSION_ID"], "owned");
    assert_eq!(env["REVERIE_MUX"], "1");
    assert_eq!(env["REVERIE_HOOK_SECRET_FILE"], "/fixture/hook-secret");
    assert_eq!(env["PATH"], "/fixture/bin");
    assert_eq!(env["KEEP"], "yes");
    assert!(env.get("CLAUDECODE").is_none());
    assert!(env.get("REVERIE_API_URL").is_none());
}

#[test]
fn shell_keeps_inherited_endpoint_and_mux_attach_removes_terminal_context() {
    let inherited = r#"{"REVERIE_API_URL":"https://office.example","CLAUDECODE":"1","TMUX":"server","TMUX_PANE":"%2","COLORTERM":"old"}"#;
    let shell = render(
        r#"{"kind":"shell","sessionId":"shell","hookSecretFile":"/fixture/hook-secret"}"#,
        inherited,
    );
    assert_eq!(shell["REVERIE_API_URL"], "https://office.example");
    assert_eq!(shell["TMUX"], "server");
    let attach = render(r#"{"kind":"muxAttach","truecolor":false}"#, inherited);
    for key in [
        "TMUX",
        "TMUX_PANE",
        "CLAUDECODE",
        "COLORTERM",
        "REVERIE_SESSION_ID",
    ] {
        assert!(attach.get(key).is_none());
    }
    let color_attach = render(r#"{"kind":"muxAttach","truecolor":true}"#, inherited);
    assert_eq!(color_attach["COLORTERM"], "truecolor");
}
