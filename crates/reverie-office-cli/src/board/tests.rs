use super::*;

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
