use super::{Directory, DirectoryOutcome, directory_command, execute};
use crate::js_json::{self, Value};
use reverie_core::chat_room::{DirectoryKind, Room};

#[test]
fn channel_creation_keeps_the_existing_record_and_utf16() {
    let command = r#"{"op":"create","owner":"office-a","name":"\ufeff\ud801 ","workspace":" team ","now":11}"#;
    let outcome = directory_command(command, &[], || Ok("generated".into())).unwrap();
    let DirectoryOutcome::Applied(Directory::Created(room)) = outcome else {
        panic!("expected a newly created channel");
    };
    let mut response = String::new();
    js_json::stringify(&Value::Object(room), &mut response);
    assert_eq!(
        response,
        r#"{"id":"generated","name":"\ud801","owner":"office-a","createdAt":11,"userReadAt":11,"members":[],"messages":[],"workspace":"team"}"#
    );
}

#[test]
fn pair_reuse_tolerates_unrelated_legacy_records_without_generating_an_id() {
    let command = r#"{"op":"openDm","participants":["","b","a","b"],"now":30}"#;
    let a = [u16::from(b'a')];
    let b = [u16::from(b'b')];
    let rooms = [
        Room {
            id: &[1],
            created_at: f64::NAN,
            kind: DirectoryKind::Direct(None),
        },
        Room {
            id: &[2],
            created_at: 20.0,
            kind: DirectoryKind::Direct(Some([&b, &a])),
        },
        Room {
            id: &[3],
            created_at: 10.0,
            kind: DirectoryKind::Direct(Some([&a, &b])),
        },
    ];
    assert_eq!(
        directory_command(command, &rooms, || panic!("an existing pair needs no ID")).unwrap(),
        DirectoryOutcome::Applied(Directory::DirectExisting(vec![3]))
    );
}

#[test]
fn roster_change_checks_limits_before_adding_a_group_participant() {
    let members = ["{}"; 50].join(",");
    let command = format!(
        r#"{{"op":"join","room":{{"kind":"dm","dm":["a","b","user"],"members":[{members}]}},"member":"c","now":1,"options":{{}}}}"#
    );
    assert_eq!(
        execute(&command).unwrap(),
        r#"{"code":"CONFLICT","error":"At most 50 members"}"#
    );
}
