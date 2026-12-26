use super::*;
use clap::Parser;

#[test]
fn decision_add_keeps_each_transport_on_its_own_authentication_headers() {
    let args = crate::Args::parse_from([
        "reverie", "board", "decision", "add", "Proceed?", "--option", "Yes", "--option", "No",
    ]);
    let crate::Action::Board(Action::Decision(decision)) = args.command else {
        panic!("expected a decision command");
    };
    let cases = [
        (
            true,
            "http://office:3000",
            "X-Reverie-Worker-Identity",
            None,
        ),
        (
            false,
            "https://office.example",
            "Cookie",
            Some("https://office.example"),
        ),
    ];
    for (worker, base, credential, expected_origin) in cases {
        let written = decision::run(
            &decision,
            base,
            vec![(credential, "fixture".into())],
            worker,
            |request| {
                assert_eq!(request.method.as_str(), "POST");
                assert_eq!(request.url, format!("{base}/api/board/decisions"));
                assert_eq!(request.headers[0], (credential, "fixture".into()));
                let origin = request.headers.iter().find(|(name, _)| *name == "Origin");
                assert_eq!(origin.map(|(_, value)| value.as_str()), expected_origin);
                Err(crate::ReadError::Status(409))
            },
        );
        assert!(written.err().unwrap().contains("revision"));
    }
}

#[test]
fn waiting_uses_the_board_attention_endpoint_and_renders_the_server_order() {
    let action = Action::Waiting;
    assert_eq!(path(&action, true).unwrap(), WAITING_PATH);
    let data = r#"{"count":2,"decisions":1,"polls":1,"items":[{"kind":"poll","key":"r:p","text":"Coffee?"},{"kind":"decision","key":"d-1","text":"Review"}]}"#;
    let wrapper = format!(r#"{{"success":true,"data":{data}}}"#);
    let (json, text) = report(&action, false, &wrapper).unwrap();
    assert_eq!(data, json);
    assert_eq!(text, "poll \"r:p\"  Coffee?\ndecision \"d-1\"  Review");
}

#[test]
fn list_without_filters_uses_only_the_issue_endpoint() {
    let action = Action::List(Filters::default());
    assert_eq!(path(&action, false).unwrap(), "/api/board/issues");
    let reply = r#"{"success":true,"data":{"rev":7,"issues":[]}}"#;
    assert_eq!(
        report(&action, false, reply).unwrap().1,
        "Board rev 7 · 0 issues"
    );
}

#[test]
fn server_gets_exact_filter_values_and_raw_json_survives() {
    let action = Action::Show(Filters {
        mine: true,
        owner: vec!["Sam & Li".into()],
        status: vec!["doing,todo".into(), "blocked".into()],
        tag: Vec::new(),
        fields: Some("id,title".into()),
    });
    let url = path(&action, true).unwrap();
    assert_eq!(
        url,
        "/api/board/issues?mine=true&owner=Sam%20%26%20Li&status=doing%2Ctodo&status=blocked&fields=id%2Ctitle"
    );
    assert!(path(&action, false).is_err());
    let reply = r#"{"success":true,"data":{"rev":3,"issues":[{"id":"i-1","title":"\ud800"}]}}"#;
    assert_eq!(
        report(&action, true, reply).unwrap().0,
        r#"{"rev":3,"issues":[{"id":"i-1","title":"\ud800"}]}"#
    );
}

#[test]
fn exact_card_checks_the_returned_id_and_escapes_terminal_input() {
    let action = Action::Card(Card::Show { id: "i:1".into() });
    assert_eq!(path(&action, true).unwrap(), "/api/board/issues/i%3A1");
    let correct =
        r#"{"success":true,"data":{"rev":3,"item":{"id":"i:1","title":"\u001b[31mtitle"}}}"#;
    let (_, formatted) = report(&action, false, correct).unwrap();
    assert!(formatted.contains(r"\u001b"));
    assert!(!formatted.contains('\u{1b}'));
    assert!(report(&action, false, &correct.replace("i:1", "i:2")).is_err());
}
