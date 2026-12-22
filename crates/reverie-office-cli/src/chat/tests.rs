use super::*;

const DIRECTORY: &str = r#"{"success":true,"data":{"rooms":[{"id":"room","name":"Office"}]}}"#;
const MESSAGE: &str = r#"{"success":true,"data":{"message":{"id":"example","text":"hello\ud800"},"readToken":"sample-receipt"}}"#;

#[test]
fn pin_reads_use_the_selected_room_without_an_acknowledgement() {
    for (shared_office, root) in [(true, "/api/office/rooms"), (false, "/api/v1/chatrooms")] {
        let (mut flow, start) = ReadFlow::start(Options {
            room: Some("Office".into()),
            shared_office,
            pins: true,
            ..Options::default()
        });
        assert!(matches!(start, Event::Request(step) if step.path == root));
        assert!(
            matches!(flow.received(200, DIRECTORY), Event::Request(step) if step.suffix() == format!("{root}/room/pins") && step.body.is_none())
        );
        let Event::Display(view) = flow.received(200, r#"{"success":true,"data":{"pins":[
            {"roomId":"room","id":"12345678-1234-4234-8234-123456789012","text":"Rule\n\u001b[2J","pinned":{"by":"Owner"}}
        ]}}"#) else {
            panic!("expected pinned message view");
        };
        let text = render(&view);
        assert!(text.contains("12345678-1234-4234-8234-123456789012"));
        assert!(text.contains("Rule"));
        assert!(!text.contains(['\n', '\x1b']));
        assert!(output_json(view, false).contains("\"pins\""));
        assert!(matches!(
            flow.displayed(),
            Event::Done {
                error: None,
                acknowledged: false
            }
        ));
    }
}

#[test]
fn a_pin_from_another_room_is_rejected() {
    let (mut flow, _) = ReadFlow::start(Options {
        pins: true,
        ..Options::default()
    });
    let _ = flow.received(200, DIRECTORY);
    assert!(matches!(
        flow.received(200, r#"{"success":true,"data":{"pins":[{"roomId":"elsewhere","id":"m","text":"rule","pinned":{}}]}}"#),
        Event::Done { error: Some(_), .. }
    ));
}

#[test]
fn shared_office_history_matches_the_selected_room_and_honors_display_limit() {
    let (mut flow, first) = ReadFlow::start(Options {
        target: Some("Office".into()),
        shared_office: true,
        limit: 1,
        ..Options::default()
    });
    assert!(matches!(first, Event::Request(request) if request.path == "/api/office/rooms"));
    let next = flow.received(200, DIRECTORY);
    assert!(matches!(next, Event::Request(request) if request.path == "/api/office/rooms/room"));
    let Event::Display(view) = flow.received(200, r#"{"success":true,"data":{
        "room":{"id":"room"},"messages":[{"text":"omitted"},{"id":"latest","deleted":true,"text":""}]
    }}"#) else {
        panic!("expected shared room view");
    };
    assert!(render(&view).contains("[deleted]"));
    let json = output_json(view, false);
    assert!(json.contains("latest"));
    assert!(!json.contains("omitted"));
}

fn exact(acknowledge: bool, part: Option<u32>) -> ReadFlow {
    let (mut flow, request) = ReadFlow::start(Options {
        message: Some("example".to_owned()),
        acknowledge,
        part,
        ..Options::default()
    });
    assert!(
        matches!(request, Event::Request(request) if request.suffix() == "/api/v1/chatrooms?member=self" && request.body.is_none())
    );
    let request = flow.received(200, DIRECTORY);
    assert!(
        matches!(request, Event::Request(request) if request.suffix() == "/api/v1/chatrooms/room/messages/example" && request.body.is_none())
    );
    flow
}

#[test]
fn exact_json_preserves_text_and_omits_the_receipt() {
    let mut flow = exact(false, None);
    let Event::Display(view) = flow.received(200, MESSAGE) else {
        panic!("expected exact message");
    };
    let output = output_json(view, false);
    assert!(output.contains(r"hello\ud800"));
    assert!(!output.contains("sample-receipt"));
    assert!(matches!(
        flow.displayed(),
        Event::Done {
            error: None,
            acknowledged: false
        }
    ));
}

#[test]
fn acknowledgement_is_explicit_and_requires_the_matching_confirmation() {
    for status in [200, 307, 0] {
        let mut flow = exact(true, None);
        assert!(matches!(flow.received(200, MESSAGE), Event::Display(_)));
        let Event::Request(request) = flow.displayed() else {
            panic!("expected acknowledgement after display");
        };
        assert_eq!(
            request.path,
            "/api/v1/chatrooms/room/messages/example/read-ack"
        );
        assert_eq!(
            request.body.as_deref(),
            Some(r#"{"readToken":"sample-receipt"}"#)
        );
        let result = flow.received(
            status,
            r#"{"success":true,"data":{"acknowledged":"example"}}"#,
        );
        assert!(
            matches!(result, Event::Done { acknowledged, .. } if acknowledged == (status == 200))
        );
    }
    let mut flow = exact(true, None);
    assert!(matches!(flow.received(200, MESSAGE), Event::Display(_)));
    assert!(matches!(flow.displayed(), Event::Request(_)));
    assert!(matches!(
        flow.received(
            200,
            r#"{"success":true,"data":{"acknowledged":"different"}}"#
        ),
        Event::Done {
            error: Some(_),
            acknowledged: false
        }
    ));
}

#[test]
fn invalid_exact_response_or_part_cannot_produce_a_write() {
    for (part, reply) in [
        (None, MESSAGE.replace("example", "different")),
        (Some(2), MESSAGE.to_owned()),
    ] {
        let mut flow = exact(true, part);
        let step = flow.received(200, &reply);
        assert!(matches!(step, Event::Done { error: Some(_), .. }));
        assert!(matches!(
            flow.displayed(),
            Event::Done { error: Some(_), .. }
        ));
    }
}
