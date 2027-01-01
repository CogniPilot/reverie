use super::*;

const CREATED: &str = include_str!("../../../tests/fixtures/mux-sessions/created.json");
const CHANGED: &str = include_str!("../../../tests/fixtures/mux-sessions/changed.json");
const EMPTY: &str = include_str!("../../../tests/fixtures/mux-sessions/empty.json");

#[test]
fn a_restart_only_keeps_its_own_publication_through_viewer_confirmation() {
    let (mut sessions, [original, ..]) = created();
    let id = original.session_id.clone();
    let claim = sessions.begin(id.clone()).unwrap();
    let target = sessions.mutation_target(&claim).unwrap();
    sessions.begin_respawn(&claim, &target).unwrap();
    let published = sessions.respawned(&claim, &target, 4242).unwrap();
    assert_ne!(published, original);
    sessions
        .change(&published, |row| {
            row.set("attached", value("true"));
        })
        .unwrap();
    assert_eq!(sessions.owned().as_slice(), std::slice::from_ref(&claim));
    let owner = sessions.get(&id).unwrap().record.get("owner").cloned();
    sessions
        .change(&published, |row| {
            row.set("owner", value(r#""other""#));
        })
        .unwrap();
    sessions
        .change(&published, |row| {
            row.set("owner", owner);
        })
        .unwrap();
    assert!(sessions.owned().is_empty());
    assert!(sessions.mutating(&id));
    sessions.release(&claim, Claimant::Console);
    assert!(!sessions.mutating(&id));
    assert_eq!(sessions.get(&id).unwrap().registration, published);
}

#[test]
fn an_owner_change_invalidates_the_restart_even_if_old_metadata_is_restored() {
    let (mut sessions, [registration, ..]) = created();
    let claim = sessions.begin(registration.session_id.clone()).unwrap();
    sessions
        .change(&registration, |row| {
            row.set("attached", value("true"));
        })
        .unwrap();
    let original = sessions.mutation_target(&claim).unwrap();
    sessions
        .change(&registration, |row| {
            row.set("owner", value(r#""new-owner""#));
        })
        .unwrap();
    sessions
        .change(&registration, |row| {
            row.set("owner", None);
        })
        .unwrap();
    assert_eq!(sessions.mutation_target(&claim), Err(Refusal::REPLACED));
    assert_eq!(
        sessions.begin_respawn(&claim, &original),
        Err(Refusal::REPLACED)
    );
}

fn value(json: &str) -> Option<Value> {
    Some(js_json::parse(json, 16).unwrap())
}

fn object(json: &str) -> Object {
    match js_json::parse(json, 16).unwrap() {
        Value::Object(object) => object,
        other => panic!("not an object: {other:?}"),
    }
}

/// A record as the manager's object literal made it: every property in the literal's order,
/// the absent ones present and undefined.
fn literal(properties: &[(&str, Option<&str>)]) -> Record {
    let mut record = Record::default();
    for (key, json) in properties {
        record.set(key, json.and_then(value));
    }
    record
}

const BOXED_NAME: &str = r#""Größe \"x\" \\ naïve   😀 \u0007""#;

/// The rows of `apps/web/test/mux-session-metadata-fixture.test.ts`, registered in its order.
fn created() -> (Sessions, [Registration; 4]) {
    let mut sessions = Sessions::default();
    let local = literal(&[
        (
            "sessionId",
            Some(r#""0b9d6c1e-6c0f-4f38-9d2e-1f0a1b2c3d4e""#),
        ),
        ("muxName", Some(r#""reverie-0b9d6c1e""#)),
        ("pid", Some("4242")),
        ("createdAt", Some("1797552000123")),
        ("workingDir", Some(r#""/home/user/project""#)),
        ("remote", None),
        ("docker", None),
        ("owner", None),
        ("mode", Some(r#""claude""#)),
        ("attached", Some("false")),
        ("name", None),
        ("statusLine", None),
    ]);
    let boxed = literal(&[
        (
            "sessionId",
            Some(r#""7f3e2d1c-0b9a-4c8d-8e7f-6a5b4c3d2e1f""#),
        ),
        ("muxName", Some(r#""reverie-7f3e2d1c""#)),
        ("pid", Some("99999")),
        ("createdAt", Some("1797552001000")),
        ("workingDir", Some(r#""/work/space dir""#)),
        ("remote", None),
        (
            "docker",
            Some(
                r#"{"containerName":"reverie-box-1","image":"example.org/reverie/base:1",
                "containerWorkdir":"/work","owned":true,
                "commands":{"claude":"claude --flag \"quoted\""},"memoryLimitGb":4.5,
                "extraExecArgs":[],"labels":{}}"#,
            ),
        ),
        ("owner", Some(r#""owner-a""#)),
        ("mode", Some(r#""codex""#)),
        ("attached", Some("false")),
        ("name", Some(BOXED_NAME)),
        ("statusLine", Some(r#""npx 'status line'""#)),
    ]);
    let discovered = literal(&[
        ("sessionId", Some(r#""restored-reverie-ab12cd34""#)),
        ("muxName", Some(r#""reverie-ab12cd34""#)),
        ("pid", Some("77")),
        ("createdAt", Some("1797552000999")),
        ("workingDir", Some(r#""/""#)),
        ("mode", Some(r#""claude""#)),
        ("attached", Some("false")),
        ("name", Some(r#""Restored: reverie-ab12cd34""#)),
        ("discovered", Some("true")),
    ]);
    let loaded = Record::from_object(object(
        r#"{"sessionId":"11111111-2222-4333-8444-555555555555","muxName":"reverie-11111111",
        "pid":1,"createdAt":1,"workingDir":"/w","mode":"shell","attached":true,
        "respawnConfig":{"enabled":true,"idleTimeoutMs":5000,"updatePrompt":"go on"},
        "ralphEnabled":true,"futureField":[1,2.5,{"a":null},-0,1e21],"10":"ten","2":"two"}"#,
    ));
    let registrations =
        [local, boxed, discovered, loaded].map(|record| sessions.register(record).unwrap());
    (sessions, registrations)
}

#[test]
fn the_document_is_byte_for_byte_what_the_console_saved_for_the_same_rows() {
    let (mut sessions, [local, boxed, discovered, loaded]) = created();
    assert_eq!(sessions.document(), CREATED);
    assert_eq!(Sessions::default().document(), EMPTY);

    // The changes of the console's fixture, in its order.
    sessions
        .change(&local, |record| {
            record.set("name", value(r#""named later""#));
            record.set("attached", value("true"));
        })
        .unwrap();
    let respawned = sessions
        .replace_pane(&local, |record| {
            record.set("pid", value("5001"));
        })
        .unwrap();
    sessions
        .change(&respawned, |record| {
            record.set("respawnConfig", value(r#"{"enabled":false}"#));
            record.set("ralphEnabled", value("false"));
        })
        .unwrap();
    sessions
        .change(&loaded, |record| {
            record.delete("respawnConfig");
            record.set("respawnConfig", value(r#"{"enabled":true}"#));
            record.set("statusLine", value(r#""late""#));
        })
        .unwrap();
    let mut again = sessions.remove(&discovered).unwrap();
    again.set("pid", value("78"));
    sessions.register(again).unwrap();
    let name = sessions
        .get(&boxed.session_id)
        .and_then(|session| session.record.get("name").cloned());
    let mut replaced = literal(&[
        (
            "sessionId",
            Some(r#""7f3e2d1c-0b9a-4c8d-8e7f-6a5b4c3d2e1f""#),
        ),
        ("muxName", Some(r#""reverie-7f3e2d1c""#)),
        ("pid", Some("100000")),
        ("createdAt", Some("1797552009000")),
        ("workingDir", Some(r#""/work/space dir""#)),
        ("remote", None),
        ("docker", None),
        ("owner", Some(r#""owner-a""#)),
        ("mode", Some(r#""shell""#)),
        ("attached", Some("false")),
    ]);
    replaced.set("name", name).set("statusLine", None);
    sessions.register(replaced).unwrap();
    assert_eq!(sessions.document(), CHANGED);
}

#[test]
fn a_saved_document_is_restored_and_written_back_unchanged() {
    for saved in [CREATED, CHANGED, EMPTY] {
        let Value::Array(rows) = js_json::parse(saved, 16).unwrap() else {
            panic!("the saved document is a list");
        };
        let rows = rows.into_iter().map(|row| match row {
            Value::Object(object) => object,
            other => panic!("not a row: {other:?}"),
        });
        assert_eq!(Sessions::restore(rows).document(), saved);
    }
    // A row without a sound session id cannot be addressed. It is still written back.
    let sessions = Sessions::restore([
        object(r#"{"sessionId":"a","muxName":"reverie-aa"}"#),
        object(r#"{"muxName":"reverie-bb","note":"no id"}"#),
        object(r#"{"sessionId":7,"muxName":"reverie-cc"}"#),
        object(r#"{"sessionId":"d","muxName":"reverie-dd"}"#),
    ]);
    assert_eq!(
        sessions
            .iter()
            .map(|session| session.registration.session_id.as_str())
            .collect::<Vec<_>>(),
        ["a", "d"]
    );
    let Value::Array(written) = js_json::parse(&sessions.document(), 16).unwrap() else {
        panic!("the document is a list");
    };
    assert_eq!(written.len(), 4);
}

#[test]
fn a_session_generation_advances_with_its_pane_and_never_goes_back() {
    let mut sessions = Sessions::default();
    let record = || {
        Record::from_object(object(
            r#"{"sessionId":"a","muxName":"reverie-aa","pid":5}"#,
        ))
    };
    let first = sessions.register(record()).unwrap();
    assert_eq!(first.generation.get(), 1);
    let other = sessions
        .register(Record::from_object(object(r#"{"sessionId":"b","pid":6}"#)))
        .unwrap();
    assert_eq!(other.generation.get(), 1, "each session counts for itself");

    // A change of properties leaves the pane and so the registration.
    sessions
        .change(&first, |record| {
            record.set("attached", value("true"));
        })
        .unwrap();
    assert_eq!(sessions.get(&first.session_id).unwrap().registration, first);

    // A replaced pane is a new registration, and the old one is refused from then on.
    let second = sessions
        .replace_pane(&first, |record| {
            record.set("pid", value("9"));
        })
        .unwrap();
    assert_eq!(second.generation.get(), 2);
    let stale = |refused: Refusal| (refused.status(), refused.error().to_owned());
    let replaced = (409, "Terminal session was replaced".to_owned());
    assert_eq!(
        stale(sessions.change(&first, |_| ()).unwrap_err()),
        replaced
    );
    assert_eq!(stale(sessions.remove(&first).unwrap_err()), replaced);
    assert_eq!(
        stale(sessions.replace_pane(&first, |_| ()).unwrap_err()),
        replaced
    );
    assert_eq!(
        sessions.get(&first.session_id).unwrap().record.text("pid"),
        None
    );
    assert_eq!(
        sessions.get(&first.session_id).unwrap().record.get("pid"),
        value("9").as_ref()
    );

    // Registered again over itself, and again after its removal: the count goes on.
    let third = sessions.register(record()).unwrap();
    assert_eq!(third.generation.get(), 3);
    sessions.remove(&third).unwrap();
    assert!(sessions.get(&third.session_id).is_none());
    assert_eq!(
        stale(sessions.change(&third, |_| ()).unwrap_err()),
        replaced
    );
    assert_eq!(sessions.register(record()).unwrap().generation.get(), 4);
    assert_eq!(sessions.get(&other.session_id).unwrap().registration, other);
}

#[test]
fn a_change_cannot_move_a_record_to_another_session() {
    let mut sessions = Sessions::default();
    let registration = sessions
        .register(Record::from_object(object(r#"{"sessionId":"a","pid":5}"#)))
        .unwrap();
    let before = sessions.document();
    for change in [
        (|record: &mut Record| {
            record.set("sessionId", value(r#""b""#));
        }) as fn(&mut Record),
        |record| {
            record.delete("sessionId");
        },
        |record| {
            record.set("sessionId", None);
        },
    ] {
        let refused = sessions.change(&registration, change).unwrap_err();
        assert_eq!(refused.status(), 400);
        assert_eq!(sessions.document(), before);
    }
    assert!(sessions.register(Record::default()).is_none());
}
