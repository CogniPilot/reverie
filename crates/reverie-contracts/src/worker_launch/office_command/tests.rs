use super::*;

const ATTEMPT: &str = "b73fcd34-3a5d-410c-ae3b-dc629a571d75";

#[test]
fn keeps_recorded_shell_and_pty_on_the_same_original_broker() {
    let recorded = RecordedLaunch::new(ATTEMPT, "/run/original 'broker'.sock").unwrap();
    let broker = text("/run/current.sock");
    let configuration = BrokerSettings {
        broker: Some(&broker),
        viewer: None,
    };
    let session = text("session");
    let cwd = text("/case");
    let command = text("cli 'two words'\nnext");
    let MuxRoute::Broker(mux) = mux_route(configuration, MuxRequest::Recorded(&recorded)).unwrap()
    else {
        panic!("expected broker route");
    };
    let shell = mux.shell(Command {
        session: &session,
        cwd: &cwd,
        text: &command,
    });
    assert_eq!(
        String::from_utf16(&shell).unwrap(),
        format!(
            "exec env REVERIE_WORKER_SOCKET='/run/original '\\''broker'\\''.sock' reverie-worker-exec --attempt-id '{ATTEMPT}' --session-id 'session' --cwd '/case' --command 'cli '\\''two words'\\''\nnext'"
        )
    );
    let pty = pty_command(
        configuration,
        &session,
        &cwd,
        text("cli"),
        vec![text("two words")],
        Some(&recorded),
    )
    .unwrap();
    assert_eq!(pty.binary, text(WORKER));
    assert_eq!(pty.broker_socket, Some(text("/run/original 'broker'.sock")));
    assert_eq!(
        pty.args,
        [
            "--attempt-id",
            ATTEMPT,
            "--session-id",
            "session",
            "--cwd",
            "/case",
            "--command",
            "'cli' 'two words'"
        ]
        .map(text)
    );
}

#[test]
fn missing_configuration_does_not_turn_a_recorded_or_protected_launch_into_a_local_command() {
    let settings = BrokerSettings {
        broker: None,
        viewer: None,
    };
    let recorded = RecordedLaunch::new(ATTEMPT, "/run/original.sock").unwrap();
    assert!(matches!(
        mux_route(settings, MuxRequest::Ordinary),
        Ok(MuxRoute::Local)
    ));
    assert!(matches!(
        mux_route(settings, MuxRequest::Recorded(&recorded)),
        Err(Refusal::RecordedEndpointUnavailable)
    ));
    assert!(matches!(
        mux_route(settings, MuxRequest::Protected),
        Err(Refusal::ResourceNeedsBroker)
    ));
    assert!(matches!(
        pty_command(settings, &[], &[], text("cli"), vec![], Some(&recorded)),
        Err(Refusal::RecordedEndpointUnavailable)
    ));
}

#[test]
fn captured_viewer_preserves_its_original_endpoint_and_never_selects_launch() {
    let broker = text("/run/broker.sock");
    let viewer = text("/run/viewer.sock");
    let session = text("first");
    let settings = BrokerSettings {
        broker: Some(&broker),
        viewer: Some(&viewer),
    };
    let endpoint = ViewerEndpoint::capture(settings, session.clone()).unwrap();
    assert_eq!(
        endpoint.check(&text("second")),
        Err(Refusal::ViewerUnavailable)
    );
    let shell = endpoint
        .command(Command {
            session: &session,
            cwd: &text("/case"),
            text: &text("cli"),
        })
        .unwrap();
    assert_eq!(
        shell,
        text(
            "exec env REVERIE_WORKER_SOCKET='/run/viewer.sock' reverie-worker-exec --attach-only --session-id 'first' --cwd '/case' --command 'cli'"
        )
    );
    let invalid = text(&format!("/{}", "λ".repeat(54)));
    let snapshot = ViewerEndpoint::capture(
        BrokerSettings {
            viewer: Some(&invalid),
            ..settings
        },
        session.clone(),
    )
    .unwrap();
    assert_eq!(snapshot.check(&session), Err(Refusal::ViewerInvalid));
    assert!(matches!(
        mux_route(settings, MuxRequest::ProtectedViewer),
        Err(Refusal::ResourceViewer)
    ));
}

#[test]
fn preserves_exact_utf16_command_units_and_leaves_local_argv_alone() {
    let input = vec![u16::from(b'X'), 0xd800, u16::from(b'\'')];
    let local = BrokerSettings {
        broker: None,
        viewer: None,
    };
    let pty = pty_command(local, &[], &[], text("cli"), vec![input.clone()], None).unwrap();
    assert_eq!(pty.binary, text("cli"));
    assert_eq!(pty.args.as_slice(), std::slice::from_ref(&input));
    let mut expected = text("'X");
    expected.push(0xd800);
    expected.extend("'\\'''".encode_utf16());
    let mut quoted = Vec::new();
    quote(&mut quoted, &input);
    assert_eq!(quoted, expected);
}
