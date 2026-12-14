use super::execute;

#[test]
fn channel_creation_keeps_the_existing_record_and_utf16() {
    let command = r#"{"op":"create","rooms":[],"owner":"office-a","name":"\ufeff\ud801 ","workspace":" team ","now":11}"#;
    let response = execute(command, || Ok("generated".into())).unwrap();
    assert_eq!(
        response,
        r#"{"value":{"id":"generated","name":"\ud801","owner":"office-a","createdAt":11,"userReadAt":11,"members":[],"messages":[],"workspace":"team"}}"#
    );
}

#[test]
fn pair_reuse_tolerates_unrelated_legacy_records_without_generating_an_id() {
    let command = r#"{"op":"openDm","rooms":[{"id":"odd","kind":"dm","dm":[false,12]},{"id":"later","kind":"dm","dm":["b","a"],"createdAt":20},{"id":"first","kind":"dm","dm":["a","b"],"createdAt":10}],"participants":["","b","a","b"],"now":30}"#;
    assert_eq!(
        execute(command, || panic!("an existing pair needs no ID")).unwrap(),
        r#"{"value":{"existing":"first"}}"#
    );
}

#[test]
fn roster_change_checks_limits_before_adding_a_group_participant() {
    let command = r#"{"op":"join","room":{"kind":"dm","dm":["a","b","user"]},"member":"c","count":50,"coordinator":false,"archived":false,"existing":false}"#;
    assert_eq!(
        execute(command, || panic!("joining needs no ID")).unwrap(),
        r#"{"code":"CONFLICT","error":"At most 50 members"}"#
    );
}
