use super::*;

fn recipe(worker_socket: bool) -> LocalMuxStartup {
    serde_json::from_value(serde_json::json!({
        "sessionId": "session-07",
        "muxName": "reverie-00000007",
        "cliDir": "/opt/provider's bin",
        "apiUrl": "https://office.invalid:3000",
        "hookSecretFile": "/office/data/hook-secret",
        "workerSocket": worker_socket,
        "cli": {
            "unset": ["CLAUDECODE"],
            "exports": [
                {"name": "COLORTERM", "value": "truecolor"},
                {"name": "CLI_ORIGINATOR", "value": {"engine": "reveriePrefixedSessionId"}},
                {"name": "CLI_PANE", "value": {"engine": "muxName"}},
                {"name": "REVERIE_SESSION_ID", "value": "registry-default"},
                {"name": "CLI_NAME", "value": {"engine": "sessionName"}}
            ]
        }
    }))
    .unwrap()
}

fn program(local: Option<LocalMuxStartup>, priority: Option<f64>) -> String {
    let command = text("provider --resume old || provider --new");
    String::from_utf16(&render_mux_startup(&command, priority, local).unwrap()).unwrap()
}

#[test]
fn the_local_pane_program_preserves_quoting_and_utf16() {
    let command = text("exec provider --resume original");
    let mut directory = text("/cases/owner's case ");
    directory.push(0xd800);
    let mut expected = text("cd '/cases/owner'\\''s case ");
    expected.push(0xd800);
    expected.extend("' && ".encode_utf16());
    expected.extend(&command);
    assert_eq!(
        render_mux_pane_program(&command, Some(&directory)),
        expected
    );
    assert_eq!(render_mux_pane_program(&command, None), command);
}

#[test]
fn preserves_the_local_command_bytes_and_reserved_environment_precedence() {
    let expected = concat!(
        "ulimit -Sn 2147483646 2>/dev/null || ulimit -n 2147483646 2>/dev/null || true && ",
        "export PATH='/opt/provider'\\''s bin':\"$PATH\" && ",
        "export LANG=C.UTF-8 && export LC_ALL=C.UTF-8 && unset CLAUDECODE && ",
        "export COLORTERM=truecolor && export CLI_ORIGINATOR=reverie_session-07 && ",
        "export CLI_PANE=reverie-00000007 && export REVERIE_SESSION_ID=registry-default && ",
        "export REVERIE_MUX=1 && export REVERIE_SESSION_ID=session-07 && ",
        "export REVERIE_MUX_NAME=reverie-00000007 && export REVERIE_API_URL=https://office.invalid:3000 && ",
        "export REVERIE_HOOK_SECRET_FILE=\"/office/data/hook-secret\" && ",
        "nice -n 19 provider --resume old || provider --new",
    );
    assert_eq!(program(Some(recipe(false)), Some(47.0)), expected);
}

#[test]
fn worker_panes_keep_the_worker_path_and_endpoint() {
    let rendered = program(Some(recipe(true)), None);
    assert!(!rendered.contains("export PATH="));
    assert!(!rendered.contains("REVERIE_API_URL"));
    assert!(rendered.contains("export REVERIE_SESSION_ID=session-07"));
    assert!(rendered.ends_with(" && provider --resume old || provider --new"));
}

#[test]
fn direct_launch_uses_ordered_edits_without_a_mux_identity() {
    let edits = recipe(false).cli.edits("session-07", None).unwrap();
    assert_eq!(edits[0], ("CLAUDECODE".into(), None));
    assert_eq!(edits[1], ("COLORTERM".into(), Some("truecolor".into())));
    assert_eq!(
        edits[2],
        ("CLI_ORIGINATOR".into(), Some("reverie_session-07".into()))
    );
    assert_eq!(
        edits[3],
        ("REVERIE_SESSION_ID".into(), Some("registry-default".into()))
    );
    assert_eq!(edits.len(), 4);
}

#[test]
fn boxed_startup_keeps_the_provider_arguments_and_no_local_prelude() {
    assert_eq!(
        program(None, Some(-30.0)),
        format!("{NOFILE} && nice -n -20 provider --resume old || provider --new"),
    );
}
