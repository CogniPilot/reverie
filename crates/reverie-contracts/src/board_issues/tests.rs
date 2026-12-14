use super::Snapshot;

const BOARD: &str = r#"{"rev":3,"issues":[
    {"id":"__proto__","ownerLabel":" \ufeffΣΑΜ\t","status":"todo","tags":["one"],"title":"\ud800"},
    {"id":"i-2","owner":"former-member","status":"doing","tags":["two"]},
    {"id":"i-3","owner":"e-2","status":"done","tags":[]}
]}"#;
const PEOPLE: &str = r#"[{"id":"e-1","name":"σαμ"},{"id":"e-2","name":"Builder"}]"#;

#[test]
fn scoped_owner_filters_and_projection_keep_order_and_utf16() {
    let snapshot = Snapshot::parse(BOARD).unwrap();
    let member: Vec<u16> = "e-1".encode_utf16().collect();
    assert_eq!(
        snapshot.owner_ids(PEOPLE).unwrap(),
        r#"{"__proto__":"e-1","i-3":"e-2"}"#
    );
    assert_eq!(
        snapshot.list(r#"{"mine":"true","owner":["former-member","e-2"],"status":"todo,doing","fields":"title,id,reason,owner"}"#, PEOPLE, Some(&member)).unwrap(),
        r#"{"rev":3,"issues":[{"title":"\ud800","id":"__proto__"},{"id":"i-2","owner":"former-member"}]}"#,
    );
    assert!(
        snapshot
            .exact("__proto__")
            .unwrap()
            .contains(r#""title":"\ud800""#)
    );
}

#[test]
fn ambiguous_display_names_never_become_an_owner_filter() {
    let people = r#"[{"id":"e-1","name":"σαμ"},{"id":"e-2","name":"ΣΑΜ"}]"#;
    let snapshot = Snapshot::parse(BOARD).unwrap();
    assert_eq!(snapshot.owner_ids(people).unwrap(), r#"{"i-3":"e-2"}"#);
    let error = snapshot
        .list(r#"{"owner":"σαμ"}"#, people, None)
        .unwrap_err();
    assert_eq!(error.status, 400);
    assert_eq!(error.message, "owner: \"σαμ\" names 2 members; use the id");
}

#[test]
fn invalid_inputs_never_fall_back_to_the_whole_board() {
    let snapshot = Snapshot::parse(BOARD).unwrap();
    for query in [
        r#"{"mine":"true"}"#,
        r#"{"mine":["false","true"]}"#,
        r#"{"owner":","}"#,
        r#"{"status":"not-a-status"}"#,
        r#"{"fields":"constructor"}"#,
        r#"{"unknown":"1"}"#,
    ] {
        assert_eq!(snapshot.list(query, PEOPLE, None).unwrap_err().status, 400);
    }
    assert_eq!(snapshot.exact("missing").unwrap_err().status, 404);
    assert_eq!(snapshot.exact("bad/id").unwrap_err().status, 400);
    assert!(Snapshot::parse(r#"{"rev":0,"issues":null}"#).is_err());
}
